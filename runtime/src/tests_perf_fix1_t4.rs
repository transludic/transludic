//! T4 (completes P13): calling a short modified code stub copied into unregistered guest heap
//! memory (too short for `code_copy`'s 16-byte match -> `Found::Nothing`) registers the page and
//! interprets it on the cold path instead of panicking with "jmp to unknown addr", while zeroed
//! memory still panics.

use crate::{CPU, CodeMap, Context, Memory};

#[test]
fn short_modified_heap_stub_is_interpreted_on_cold_fallback() {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x10_0000),
        CodeMap::EMPTY,
        CodeMap::EMPTY,
    );
    // Register an image code range far away so `ANY_RANGE` is true and the heap page at 0x60000
    // is NOT registered as a code page.
    crate::interp::add_code_range(0x10000, 0x11000, true);

    // 12-byte modified stub on an unregistered heap page (0x60000):
    //   8b 44 24 04       mov eax, [esp + 4]
    //   83 c0 2a          add eax, 42
    //   66 90             nop (2 bytes)
    //   90 90             nop; nop
    //   c3                ret
    let stub: [u8; 12] = [
        0x8b, 0x44, 0x24, 0x04, 0x83, 0xc0, 0x2a, 0x66, 0x90, 0x90, 0x90, 0xc3,
    ];
    let stub_pc: u32 = 0x60000;
    let stack: u32 = 0x80000;
    let done: u32 = 0xdead_0000;
    ctx.memory.write(stub_pc, stub);
    ctx.cpu.regs.esp = stack;
    ctx.memory.write::<u32>(stack, done);
    ctx.memory.write::<u32>(stack + 4, 100);

    let ret = ctx.dispatch(stub_pc);
    assert_eq!(ret, done);
    assert_eq!(ctx.cpu.regs.eax, 142);
}

#[test]
fn zeroed_unregistered_page_still_panics() {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x10_0000),
        CodeMap::EMPTY,
        CodeMap::EMPTY,
    );
    crate::interp::add_code_range(0x10000, 0x11000, true);
    // Unregistered zeroed page at 0x70000 must NOT be accepted.
    assert!(crate::interp::try_accept_unregistered(&ctx, 0x70000).is_none());
    // Same for `int3` padding.
    ctx.memory
        .write::<[u8; 4]>(0x71000, [0xcc, 0xcc, 0xcc, 0xcc]);
    assert!(crate::interp::try_accept_unregistered(&ctx, 0x71000).is_none());
}

/// Code in a block the program freed or shrank away isn't accepted again, though its bytes are
/// still there; once the page is registered anew it is.
#[test]
fn removed_code_page_is_not_accepted_again() {
    let mut ctx = Context::new(
        CPU::default(),
        0,
        0,
        Memory::leak_new(0x10_0000),
        CodeMap::EMPTY,
        CodeMap::EMPTY,
    );
    // A page no other test of this process uses: add eax, 42; ret.
    let pc: u32 = 0x9_3000;
    ctx.memory.write::<[u8; 4]>(pc, [0x83, 0xc0, 0x2a, 0xc3]);
    crate::interp::add_code_range(pc, pc + 0x1000, false);
    crate::interp::remove_code_range(pc, pc + 0x1000);
    assert!(crate::interp::try_accept_unregistered(&ctx, pc).is_none());
    crate::interp::add_code_range(pc, pc + 0x1000, false);
    assert!(crate::interp::entry(&ctx, pc).is_some());
}

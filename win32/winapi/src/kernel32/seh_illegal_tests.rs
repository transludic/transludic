//! Invalid opcodes raised through SEH (seh_illegal_instruction, deusex-web issue 2821). Expected
//! values: Wine dlls/ntdll/unix/signal_i386.c segv_handler (TRAP_x86_PRIVINFLT ->
//! EXCEPTION_ILLEGAL_INSTRUCTION, a continuable record with no parameters, ExceptionAddress =
//! the faulting EIP), the CONTEXT as RaiseException's.

use super::*;
use crate::test_util::{CALLBACK_C, context};

const FS: u32 = 0x5000;
const FRAME: u32 = 0x5100;

#[test]
fn invalid_opcode_calls_the_first_handler() {
    let mut ctx = context();
    ctx.cpu.regs.fs_base = FS;
    ctx.memory.write::<u32>(FRAME, 0xffff_ffff);
    ctx.memory.write::<u32>(FRAME + 4, CALLBACK_C);
    ctx.memory.write::<u32>(FS, FRAME);
    ctx.cpu.regs.eax = 0x1234;
    let esp = ctx.cpu.regs.esp;
    let to = seh_illegal_instruction(&mut ctx, 0x40_1000);
    assert_eq!(to, Some(CALLBACK_C), "the head frame's handler runs next");
    let sp = ctx.cpu.regs.esp;
    let m = &ctx.memory;
    assert_eq!(m.read::<u32>(sp), SEH_AFTER_HANDLER);
    let (rec, frame, cx) = (
        m.read::<u32>(sp + 4),
        m.read::<u32>(sp + 8),
        m.read::<u32>(sp + 12),
    );
    assert_eq!(frame, FRAME);
    assert_eq!(
        m.read::<u32>(rec),
        0xc000_001d,
        "EXCEPTION_ILLEGAL_INSTRUCTION"
    );
    assert_eq!(m.read::<u32>(rec + 4), 0, "continuable");
    assert_eq!(
        m.read::<u32>(rec + 12),
        0x40_1000,
        "ExceptionAddress: the instruction"
    );
    assert_eq!(m.read::<u32>(rec + 16), 0, "no parameters");
    assert_eq!(
        m.read::<u32>(cx + CTX_EIP),
        0x40_1000,
        "a fault: Eip is the instruction"
    );
    assert_eq!(m.read::<u32>(cx + CTX_ESP), esp);
    assert_eq!(m.read::<u32>(cx + CTX_EAX), 0x1234);
}

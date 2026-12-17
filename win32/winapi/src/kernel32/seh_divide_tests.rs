//! Integer divide errors raised through SEH (seh_divide_error, issue 1526). Expected values:
//! Wine dlls/ntdll/unix/signal_i386.c fpe_handler (TRAP_x86_DIVIDE ->
//! EXCEPTION_INT_DIVIDE_BY_ZERO, ExceptionAddress = the faulting EIP; Wine's ntdll exception
//! tests have no integer-divide case on i386), the CONTEXT as RaiseException's.

use super::*;
use crate::test_util::{CALLBACK_C, context};

const FS: u32 = 0x5000;
const FRAME: u32 = 0x5100;

#[test]
fn zero_divisor_calls_the_first_handler() {
    let mut ctx = context();
    ctx.cpu.regs.fs_base = FS;
    ctx.memory.write::<u32>(FRAME, 0xffff_ffff);
    ctx.memory.write::<u32>(FRAME + 4, CALLBACK_C);
    ctx.memory.write::<u32>(FS, FRAME);
    ctx.cpu.regs.eax = 0x1234;
    ctx.cpu.regs.ecx = 0;
    let esp = ctx.cpu.regs.esp;
    let to = seh_divide_error(&mut ctx, 0x40_1000, 0x40_1002, true);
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
        0xc000_0094,
        "EXCEPTION_INT_DIVIDE_BY_ZERO"
    );
    assert_eq!(m.read::<u32>(rec + 4), 0, "continuable");
    assert_eq!(
        m.read::<u32>(rec + 12),
        0x40_1000,
        "ExceptionAddress: the div"
    );
    assert_eq!(m.read::<u32>(rec + 16), 0, "no parameters");
    assert_eq!(
        m.read::<u32>(cx + CTX_EIP),
        0x40_1000,
        "a fault: Eip is the div"
    );
    assert_eq!(m.read::<u32>(cx + CTX_ESP), esp);
    assert_eq!(m.read::<u32>(cx + CTX_EAX), 0x1234);
}

/// A quotient overflow keeps the translation's truncated result (a logged faked!; Wine raises
/// EXCEPTION_INT_DIVIDE_BY_ZERO for it too).
#[test]
fn quotient_overflow_is_not_raised() {
    let mut ctx = context();
    assert_eq!(
        seh_divide_error(&mut ctx, 0x40_1000, 0x40_1002, false),
        None
    );
}

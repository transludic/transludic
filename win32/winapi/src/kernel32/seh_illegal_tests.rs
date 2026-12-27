//! Invalid opcodes raised through SEH (seh_illegal_instruction, deusex-web issue 2821). Expected
//! values: Wine dlls/ntdll/unix/signal_i386.c segv_handler (TRAP_x86_PRIVINFLT ->
//! EXCEPTION_ILLEGAL_INSTRUCTION, a continuable record with no parameters, ExceptionAddress =
//! the faulting EIP), the CONTEXT as RaiseException's.

use super::*;
use crate::test_util::{CALLBACK_C, ON_CALLBACK, context};
use std::{cell::RefCell, rc::Rc};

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
    let seen = Rc::new(RefCell::new(false));
    let s = seen.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, addr, a| {
            assert_eq!(addr, CALLBACK_C, "the head frame's handler runs first");
            let m = &ctx.memory;
            let (rec, frame, cx) = (a[0], a[1], a[2]);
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
            *s.borrow_mut() = true;
            ctx.cpu.regs.eax = 0;
        }))
    });
    let to = seh_illegal_instruction(&mut ctx, 0x40_1000);
    ON_CALLBACK.with(|c| *c.borrow_mut() = None);
    assert!(*seen.borrow(), "the head frame's handler ran");
    assert_eq!(to, Some(0x40_1000));
}

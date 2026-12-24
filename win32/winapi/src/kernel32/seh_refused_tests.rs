//! RaiseException called where the call is refused: at the depth bound, and with an interrupt
//! requested (bound 0). tc's IR mode calls imports through `dispatch` (runtime tcir.rs
//! tcir_dispatch), which refuses a builtin like a translated function (machine.rs run_builtin)
//! and leaves it to the trampoline. The program must see what it sees from any other call.
//!
//! Expected: Wine dlls/ntdll/signal_i386.c call_stack_handlers. The frame's handler is called
//! once, and ExceptionContinueExecution resumes the CONTEXT, so RaiseException returns to its
//! caller with its four arguments popped (stdcall). The address the handler sees is only compared
//! with an unrefused call's: winapi gives the caller's return address, while in Wine
//! (dlls/kernelbase/debug.c RaiseException) it lies inside RaiseException, which has no guest
//! code here.

use crate::test_util::{context_with, in_own_process, push_call};
use runtime::{Cont, ContFn, Context, FuncFn};
use std::cell::{Cell, RefCell};

const FS: u32 = 0x5000;
const FRAME: u32 = 0x5100;
/// The program's code: a function, where its import call returns to, its exception handler.
const CALLER: u32 = 0x1000;
const AFTER_CALL: u32 = 0x1010;
const HANDLER: u32 = 0x1100;
const RAISE: u32 = 0x1200;
const STACK: u32 = 0x8000;

thread_local! {
    /// The ExceptionAddress each handler call saw.
    static SEEN: RefCell<Vec<u32>> = const { RefCell::new(Vec::new()) };
    /// Request an interrupt just before the import call.
    static INTERRUPT: Cell<bool> = const { Cell::new(false) };
}

/// The frame's handler (cdecl): ExceptionContinueExecution, so RaiseException returns.
fn handler(ctx: &mut Context) -> Cont {
    let ret = ctx.pop32();
    let rec = ctx.memory.read::<u32>(ctx.cpu.regs.esp);
    let at = ctx.memory.read::<u32>(rec + 12);
    SEEN.with(|s| s.borrow_mut().push(at));
    ctx.cpu.regs.eax = 0;
    ctx.indirect32(ret)
}

/// `RaiseException(0x406d1388, 0, 0, NULL); return 7;` as tc's IR mode runs it: one level of
/// nesting, the import through dispatch, any other return address handed up.
fn caller(ctx: &mut Context, pc: u32) -> u32 {
    if ctx.depth >= runtime::max_depth() {
        return pc;
    }
    if pc == CALLER {
        push_call(ctx, &[0x406d_1388, 0, 0, 0]);
        let esp = ctx.cpu.regs.esp;
        ctx.memory.write::<u32>(esp, AFTER_CALL);
        if INTERRUPT.take() {
            runtime::interrupt::request();
        }
        ctx.depth += 1;
        let r = ctx.dispatch(RAISE);
        ctx.depth -= 1;
        if r != AFTER_CALL {
            ctx.unwinding = true;
            return r;
        }
    }
    ctx.cpu.regs.eax = 7;
    ctx.pop32()
}

static FUNCS: [(u32, FuncFn); 2] = [(CALLER, caller), (AFTER_CALL, caller)];

/// Call the function from the host at nesting level `depth`.
fn run(depth: u32) {
    let mut ctx = context_with(0x10000);
    let blocks = crate::reserved::with_reserved(vec![
        (HANDLER, handler as ContFn),
        (RAISE, super::RaiseException_stdcall),
    ]);
    ctx.blocks = Box::leak(blocks.into_boxed_slice());
    ctx.funcs = &FUNCS;
    ctx.cpu.regs.fs_base = FS;
    ctx.memory.write::<u32>(FRAME, 0xffff_ffff);
    ctx.memory.write::<u32>(FRAME + 4, HANDLER);
    ctx.memory.write::<u32>(FS, FRAME);
    ctx.cpu.regs.esp = STACK;
    ctx.depth = depth;
    ctx.call32_x86(Cont(Context::enter_func, CALLER), vec![]);
    assert_eq!(
        SEEN.take(),
        [AFTER_CALL],
        "one handler call, with the address an unrefused call gives"
    );
    assert_eq!(ctx.cpu.regs.eax, 7, "the function went on after the call");
    assert_eq!(ctx.cpu.regs.esp, STACK);
    assert_eq!(ctx.redirect, 0, "no transfer left over");
    assert_eq!(ctx.depth, depth);
}

#[test]
fn raise_exception_not_refused() {
    run(0);
}

/// The bound is u32::MAX here: the function is entered one below it and its call is at it.
#[test]
fn raise_exception_refused_at_the_depth_bound() {
    run(u32::MAX);
}

/// The request comes after the function was entered. (The bound is global: a process alone.)
#[test]
fn raise_exception_refused_for_an_interrupt() {
    in_own_process(
        concat!(module_path!(), "::raise_exception_refused_for_an_interrupt"),
        || {
            runtime::interrupt::set_max_depth(100);
            INTERRUPT.set(true);
            run(0);
            assert_eq!(runtime::max_depth(), 100, "the interrupt was served");
        },
    );
}

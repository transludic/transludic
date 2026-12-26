//! tcir_trap's result, by exit kind, after an instruction tc IR leaves to a step (runtime
//! interp/step.rs; deusex-web issue 2958): what compiled code returns from its trap exit. The
//! instructions' own results are checked against the processor in the runtime's tests
//! (interp/tests_step_rows.rs); here, that each way on reaches `enter` as the kind its
//! `finish` handles that way. Expected control flow: Intel SDM vol. 2 (RET), vol. 3A 6.15
//! (#DE and #UD are faults: the handler runs next, nothing changed).

use std::cell::Cell;

use runtime::{Context, Flags};

use crate::ir::{EXIT_JUMP, EXIT_RET, EXIT_UNWIND};
use crate::tests_exec::{CODE, DONE, STACK, serial, test_ctx};
use crate::tests_tcexec::{DivMode, with_div_mode};

thread_local! {
    static UD_TO: Cell<Option<u32>> = const { Cell::new(None) };
    static UD_AT: Cell<u32> = const { Cell::new(0) };
}

/// The tests' #UD hook (one per process: runtime::set_illegal_instruction_hook): a handler
/// only on a thread that named one, so every other test sees none, as before the hook.
fn ud_hook(_: &mut Context, ip: u32) -> Option<u32> {
    let to = UD_TO.get()?;
    UD_AT.set(ip);
    Some(to)
}

/// tcir_trap at CODE holding `code`: (kind, pc).
fn trap(ctx: &mut Context, code: &[u8]) -> (u32, u32) {
    for (k, b) in code.iter().enumerate() {
        ctx.memory.write::<u8>(CODE + k as u32, *b);
    }
    // SAFETY: `st` is the context's CPU, as compiled code is entered with.
    let st = unsafe { (ctx as *mut Context as *mut u8).add(std::mem::offset_of!(Context, cpu)) };
    let r = unsafe { runtime::tcir::tcir_trap(st, CODE) };
    ((r >> 32) as u32, r as u32)
}

fn ctx() -> Context {
    let mut ctx = test_ctx(1);
    ctx.cpu.regs.esp = STACK;
    ctx
}

#[test]
fn tc_step_exit_kinds() {
    let _serial = serial();
    // inc eax: on at the next instruction.
    let mut c = ctx();
    assert_eq!(trap(&mut c, &[0x40]), (EXIT_JUMP, CODE + 1));
    assert_eq!(c.cpu.regs.eax, 1);
    // ret: the function returned.
    let mut c = ctx();
    c.push32(DONE);
    assert_eq!(trap(&mut c, &[0xc3]), (EXIT_RET, DONE));
    assert_eq!(c.cpu.regs.esp, STACK);
    // std; cld; ret: with DF set the interpreter carries on, to the function's return.
    let mut c = ctx();
    c.push32(DONE);
    assert_eq!(trap(&mut c, &[0xfd, 0xfc, 0xc3]), (EXIT_RET, DONE));
    assert!(!c.cpu.flags.contains(Flags::DF));
    // div ecx by zero: out to the handler.
    let mut c = ctx();
    c.cpu.regs.eax = 7;
    let calls = with_div_mode(DivMode::Unwind(0x5000), || {
        assert_eq!(trap(&mut c, &[0xf7, 0xf1]), (EXIT_UNWIND, 0x5000));
    });
    assert_eq!((calls, c.cpu.regs.eax), (1, 7));
    // ud2, and bytes that are no instruction (FF /7): out to the handler, which was given the
    // instruction's address.
    runtime::set_illegal_instruction_hook(ud_hook);
    for code in [&[0x0f, 0x0b][..], &[0xff, 0xff]] {
        let mut c = ctx();
        c.cpu.regs.eax = 7;
        UD_TO.set(Some(0x6000));
        UD_AT.set(0);
        let r = trap(&mut c, code);
        UD_TO.set(None);
        assert_eq!(r, (EXIT_UNWIND, 0x6000), "{code:02x?}");
        assert_eq!((UD_AT.get(), c.cpu.regs.eax), (CODE, 7), "{code:02x?}");
    }
}

//! Issue 1725: while a flat program's real-mode code runs in the interpreter (DPMI 0300h-0302h,
//! a reflected IRQ), its mouse event handler (protected-mode code, 000Ch) isn't called: the
//! events wait for the next call after that code is done, instead of going to the handler's
//! selector:offset as a real-mode far call.

use std::cell::Cell;

use runtime::{Cont, ContFn, RETURN_FROM_X86_ADDR32};

use super::*;
use crate::flat::bios::{int33, mouse_events};

const HANDLER: u32 = 0x1000;

thread_local! {
    static CALLS: Cell<u32> = const { Cell::new(0) };
}

fn handler(ctx: &mut Context) -> Cont {
    ctx.pop32();
    CALLS.set(CALLS.get() + 1);
    ctx.pop32(); // cs
    Cont(Context::return_from_x86, 0)
}

static BLOCKS: [(u32, ContFn); 2] = [
    (HANDLER, handler),
    (RETURN_FROM_X86_ADDR32, Context::return_from_x86),
];

#[test]
fn handler_waits_while_real_mode_code_runs() {
    run(|| {
        let mut c = ctx_with(&BLOCKS);
        crate::flat::setup_real_mode(&mut c.memory, "", "C:\\TEST.EXE");
        c.cpu.regs.esp = 0x8000;
        c.cpu.regs.ss = SEL_DATA;
        c.cpu.regs.set_ax(0x0000);
        int33(&mut c);
        c.cpu.regs.set_ax(0x000c);
        c.cpu.regs.set_cx(0x01); // motion
        c.cpu.regs.edx = HANDLER;
        int33(&mut c);
        CALLS.set(0);
        state().mouse.motion(5, 0);
        // Interpreted real-mode code runs (its registers are real mode's).
        crate::flat::dpmi::set_rm_depth(1, 0);
        c.cpu.real_mode = true;
        mouse_events(&mut c);
        assert_eq!(CALLS.get(), 0, "not called from real-mode code");
        crate::flat::dpmi::set_rm_depth(0, 0);
        c.cpu.real_mode = false;
        mouse_events(&mut c);
        assert_eq!(CALLS.get(), 1, "the motion came after");
    });
}

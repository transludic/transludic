//! A touch with a program that takes the mouse through its event handler (int 33h 000Ch, RBIL
//! INT 33/AX=000Ch: a far procedure called with AX = the events, BX the buttons): staged motion
//! (deusex-web issue 1667) never keeps a press from it, and a motion-only handler doesn't use up
//! a press that the program reads with 0003h.

use std::cell::RefCell;

use runtime::{Cont, ContFn, RETURN_FROM_X86_ADDR32, Regs};

use super::*;
use crate::flat::bios::{int33, mouse_events};
use crate::flat::hw::mouse_to;

/// The program's handler: records the registers it was called with.
const HANDLER: u32 = 0x1000;

thread_local! {
    static CALLS: RefCell<Vec<Regs>> = const { RefCell::new(Vec::new()) };
}

fn calls() -> Vec<Regs> {
    CALLS.with(|c| std::mem::take(&mut *c.borrow_mut()))
}

/// Builtins run with the caller's return address already taken and the runtime's marker
/// pushed in its place: pop that, then cs.
fn handler(ctx: &mut Context) -> Cont {
    ctx.pop32();
    CALLS.with(|c| c.borrow_mut().push(ctx.cpu.regs));
    ctx.pop32(); // cs
    Cont(Context::return_from_x86, 0)
}

static BLOCKS: [(u32, ContFn); 2] = [
    (HANDLER, handler),
    (RETURN_FROM_X86_ADDR32, Context::return_from_x86),
];

fn machine() -> Context {
    let mut c = ctx_with(&BLOCKS);
    crate::flat::setup_real_mode(&mut c.memory, "", "C:\\TEST.EXE");
    c.cpu.regs.esp = 0x8000;
    c.cpu.regs.ss = SEL_DATA;
    c.cpu.regs.set_ax(0x0000);
    int33(&mut c);
    state().vga.window_size = (640, 400);
    state().vga.frame_size = (320, 200);
    c
}

fn install(c: &mut Context, mask: u16) {
    c.cpu.regs.set_ax(0x000c);
    c.cpu.regs.set_cx(mask);
    c.cpu.regs.edx = HANDLER;
    int33(c);
    calls();
}

/// A program with a button handler that flushed the counters once (000Bh at init) and draws a
/// counter cursor (opted in): a landing stages the counters, and the handler gets the press
/// anyway, at once, not after counter reads it never makes.
#[test]
fn a_button_handler_gets_a_press_while_motion_is_staged() {
    run(|| {
        let mut c = machine();
        state().hw.counter_cursor = true;
        c.cpu.regs.set_ax(0x000b);
        int33(&mut c);
        install(&mut c, 0x06); // left press, left release
        mouse_to(&mut state(), 75, 165, true);
        state().mouse.button(0, true);
        mouse_events(&mut c);
        let seen = calls();
        assert_eq!(seen.len(), 1, "the handler is called");
        assert_eq!(seen[0].eax & 0xffff, 0x0002, "for the press");
        assert_eq!(seen[0].ebx & 0xffff, 1);
        state().mouse.button(0, false);
        mouse_events(&mut c);
        let seen = calls();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].eax & 0xffff, 0x0004, "then the release");
    });
}

/// Taps while motion stays staged (a program that reads neither the counters nor the buttons
/// for a while) are queued only up to a bound: past it, the staging ends and they all happen.
#[test]
fn taps_held_behind_staged_motion_are_bounded() {
    run(|| {
        let mut c = machine();
        state().hw.counter_cursor = true;
        c.cpu.regs.set_ax(0x000b);
        int33(&mut c);
        mouse_to(&mut state(), 75, 165, true);
        for _ in 0..100 {
            state().mouse.button(0, true);
            state().mouse.button(0, false);
        }
        assert!(
            state().mouse.held_count() <= 16,
            "held: {}",
            state().mouse.held_count()
        );
        c.cpu.regs.set_ax(0x0005);
        c.cpu.regs.set_bx(0);
        int33(&mut c);
        assert!(c.cpu.regs.get_bx() >= 1, "the presses were counted");
    });
}

/// A handler for motion only (mask 01h) with 0003h polling for the buttons: the handler's
/// call doesn't count as reading the buttons, so a tap between two polls is still read down.
#[test]
fn a_motion_handler_doesnt_use_up_a_tap() {
    run(|| {
        let mut c = machine();
        install(&mut c, 0x01);
        mouse_to(&mut state(), 50, 150, true);
        state().mouse.button(0, true);
        state().mouse.button(0, false);
        mouse_events(&mut c);
        assert_eq!(calls().len(), 1, "the motion handler is called");
        c.cpu.regs.set_ax(0x0003);
        int33(&mut c);
        assert_eq!(c.cpu.regs.get_bx(), 1, "0003h still reads the tap's press");
        int33(&mut c);
        assert_eq!(c.cpu.regs.get_bx(), 0, "then the release");
    });
}

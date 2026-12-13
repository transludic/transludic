//! A touch or a pointer without lock (host::Message::MouseTo, at a pixel of the page's frame) puts
//! the int 33h pointer under it (deusex-web issue 1657): the frame maps linearly onto the range
//! the program set (RBIL INT 33/AX=0007h, 0008h) or the reset's 640x200, so 0003h reads the
//! finger's place; the motion counters (000Bh) get the pixels moved, none when a finger lands.

use super::*;
use crate::flat::bios::int33;
use crate::flat::hw::mouse_to;

fn pos(c: &mut Context) -> (u16, u16) {
    c.cpu.regs.set_ax(0x0003);
    int33(c);
    (c.cpu.regs.get_cx(), c.cpu.regs.get_dx())
}

fn mickeys(c: &mut Context) -> (i16, i16) {
    c.cpu.regs.set_ax(0x000b);
    int33(c);
    (c.cpu.regs.get_cx() as i16, c.cpu.regs.get_dx() as i16)
}

#[test]
fn mouse_to_puts_the_pointer_under_the_finger() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_ax(0x0000);
        int33(&mut c);
        // Mode 13h shown at 2x: a 640x400 frame over the reset's 640x200 range.
        state().vga.window_size = (640, 400);
        mouse_to(&mut state(), 100, 300, true);
        assert_eq!(pos(&mut c), (100, 150));
        assert_eq!(
            mickeys(&mut c),
            (0, 0),
            "a finger landing doesn't move the counters"
        );
        // A drag: the counters get the frame pixels moved.
        mouse_to(&mut state(), 130, 280, false);
        assert_eq!(pos(&mut c), (130, 140));
        assert_eq!(mickeys(&mut c), (30, -20));
        // A program's own range (X-COM: 0-319 x 0-199) maps the frame onto it.
        c.cpu.regs.set_ax(0x0007);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(319);
        int33(&mut c);
        c.cpu.regs.set_ax(0x0008);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(199);
        int33(&mut c);
        mouse_to(&mut state(), 506, 24, true);
        assert_eq!(pos(&mut c), (253, 12));
        // Past the frame's edge: clamped to the range.
        mouse_to(&mut state(), 5000, -40, true);
        assert_eq!(pos(&mut c), (319, 0));
        // A VBE 640x480 frame over a 640x480 range: one to one.
        state().vga.window_size = (640, 480);
        c.cpu.regs.set_ax(0x0007);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(639);
        int33(&mut c);
        c.cpu.regs.set_ax(0x0008);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(479);
        int33(&mut c);
        mouse_to(&mut state(), 412, 377, true);
        assert_eq!(pos(&mut c), (412, 377));
    });
}

fn buttons(c: &mut Context) -> u16 {
    c.cpu.regs.set_ax(0x0003);
    int33(c);
    c.cpu.regs.get_bx()
}

/// A tap's press and release in one host batch (or faster than the program polls): a program
/// that polls 0003h (X-COM) still reads the button down once, at the tap's place, and up after.
#[test]
fn a_tap_between_two_polls_is_seen() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_ax(0x0000);
        int33(&mut c);
        state().vga.window_size = (640, 400);
        mouse_to(&mut state(), 100, 300, true);
        state().mouse.button(0, true);
        state().mouse.button(0, false);
        assert_eq!(buttons(&mut c), 1, "the press is read");
        assert_eq!(pos(&mut c), (100, 150));
        assert_eq!(buttons(&mut c), 0, "then the release");
        c.cpu.regs.set_ax(0x0006);
        c.cpu.regs.set_bx(0);
        int33(&mut c);
        assert_eq!(c.cpu.regs.get_bx(), 1, "one release counted");
        // A press the program has read is released at once.
        state().mouse.button(0, true);
        assert_eq!(buttons(&mut c), 1);
        state().mouse.button(0, false);
        assert_eq!(buttons(&mut c), 0);
    });
}

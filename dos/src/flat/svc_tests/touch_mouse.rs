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
        // Mode 13h: the page shows the 320x200 surface (the native window is 2x: 640x400); the
        // frame maps onto the reset's 640x200 range (deusex-web issue 1672).
        state().vga.window_size = (640, 400);
        state().vga.frame_size = (320, 200);
        mouse_to(&mut state(), 50, 150, true);
        assert_eq!(pos(&mut c), (100, 150));
        assert_eq!(
            mickeys(&mut c),
            (0, 0),
            "a finger landing doesn't move the counters"
        );
        // A drag: the counters get the frame pixels moved.
        mouse_to(&mut state(), 65, 140, false);
        assert_eq!(pos(&mut c), (130, 140));
        assert_eq!(mickeys(&mut c), (15, -10), "the frame pixels moved");
        // A program's own range (X-COM: 0-319 x 0-199) maps the frame onto it.
        c.cpu.regs.set_ax(0x0007);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(319);
        int33(&mut c);
        c.cpu.regs.set_ax(0x0008);
        c.cpu.regs.set_cx(0);
        c.cpu.regs.set_dx(199);
        int33(&mut c);
        mouse_to(&mut state(), 253, 12, true);
        assert_eq!(pos(&mut c), (253, 12));
        // Past the frame's edge: clamped to the range.
        mouse_to(&mut state(), 2500, -20, true);
        assert_eq!(pos(&mut c), (319, 0));
        // A VBE 640x480 frame over a 640x480 range: one to one.
        state().vga.window_size = (640, 480);
        state().vga.frame_size = (640, 480);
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
        state().vga.frame_size = (320, 200);
        mouse_to(&mut state(), 50, 150, true);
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

/// A program that draws its cursor from the motion counters (Sam & Max: 0003h and 000Bh only):
/// a finger landing moves the counters too, staged over two 000Bh reads (pinned top-left, then
/// to the finger, in mickeys at the reset's ratios), and the tap's click waits for them, so it
/// lands where the cursor ends (deusex-web issue 1667).
#[test]
fn a_landing_moves_a_cursor_drawn_from_the_counters() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_ax(0x0000);
        int33(&mut c);
        state().vga.window_size = (640, 400);
        state().vga.frame_size = (320, 200);
        // Opted in (THESEUS_DOS_COUNTER_CURSOR, the page's PROGRAMS entry for sam_prog).
        state().hw.counter_cursor = true;
        assert_eq!(mickeys(&mut c), (0, 0), "the program reads the counters");
        mouse_to(&mut state(), 75, 165, true);
        state().mouse.button(0, true);
        state().mouse.button(0, false);
        assert_eq!(buttons(&mut c), 0, "the click waits for the cursor");
        assert_eq!(mickeys(&mut c), (-16000, -16000), "pinned top-left");
        assert_eq!(buttons(&mut c), 0);
        assert_eq!(
            mickeys(&mut c),
            (150, 330),
            "then to the finger, at the reset's 8 and 16 mickeys per 8 pixels"
        );
        c.cpu.regs.set_ax(0x0003);
        int33(&mut c);
        assert_eq!(
            (
                c.cpu.regs.get_bx(),
                c.cpu.regs.get_cx(),
                c.cpu.regs.get_dx()
            ),
            (1, 150, 165),
            "the click, where the cursor is"
        );
        assert_eq!(buttons(&mut c), 0);
        assert_eq!(mickeys(&mut c), (0, 0));
        // A drag after it: the frame pixels moved, as before.
        mouse_to(&mut state(), 80, 160, false);
        assert_eq!(mickeys(&mut c), (5, -5));
        // A program that stops reading the counters still gets its buttons.
        mouse_to(&mut state(), 5, 5, true);
        state().mouse.button(0, true);
        for _ in 0..16 {
            assert_eq!(buttons(&mut c), 0);
        }
        assert_eq!(buttons(&mut c), 1, "held for 16 button reads, then pressed");
    });
}

/// Without the opt-in (THESEUS_DOS_COUNTER_CURSOR), a finger landing or a pointer without lock
/// feeds no motion even to a program that reads the counters: Duke Nukem 3D and Shadow Warrior
/// turn by 000Bh, and a click must not turn the view (deusex-web review of issue 1667).
#[test]
fn a_landing_moves_no_counters_without_the_opt_in() {
    run(|| {
        let mut c = ctx();
        c.cpu.regs.set_ax(0x0000);
        int33(&mut c);
        state().vga.window_size = (640, 400);
        state().vga.frame_size = (320, 200);
        assert_eq!(mickeys(&mut c), (0, 0), "the program reads the counters");
        mouse_to(&mut state(), 75, 165, true);
        state().mouse.button(0, true);
        assert_eq!(mickeys(&mut c), (0, 0), "no motion on a homed MouseTo");
        assert_eq!(mickeys(&mut c), (0, 0));
        assert_eq!(buttons(&mut c), 1, "the click comes at once");
    });
}

/// Sets an environment variable for one test and removes it when dropped, a panicking
/// assertion included, so later jobs on the worker don't see it.
struct EnvVar(&'static str);

impl EnvVar {
    fn set(key: &'static str, value: &str) -> Self {
        // SAFETY: the environment is process-wide and set_var needs no concurrent reader. The
        // service tests run one at a time on the worker thread (mod.rs `run`), and nothing else
        // in this crate's tests touches THESEUS_DOS_COUNTER_CURSOR or THESEUS_X87_PC.
        unsafe { envvar::set_var(key, value) };
        EnvVar(key)
    }
}

impl Drop for EnvVar {
    fn drop(&mut self) {
        // SAFETY: as in `set`.
        unsafe { envvar::remove_var(self.0) };
    }
}

fn dummy_entry(_: &mut Context) -> runtime::Cont {
    runtime::Cont(dummy_entry, 0)
}

/// The opt-in reaches a real-mode program too (deusex-web issue 1691): Fate of Atlantis starts
/// through crate::load_path and dos::start, never flat::run_titled, so the real-mode loader
/// (load_image_path, through flat::setup_bios) must read THESEUS_DOS_COUNTER_CURSOR.
#[test]
fn the_counter_cursor_opt_in_reaches_a_real_mode_program() {
    run(|| {
        let _var = EnvVar::set("THESEUS_DOS_COUNTER_CURSOR", "1");
        let exe = runtime::EXEData {
            image_base: 0x2100 << 4,
            resources: 0..0,
            blocks: runtime::CodeMap::EMPTY,
            funcs: runtime::CodeMap::EMPTY,
            init: |_, _, _| {},
            entry_point: runtime::Cont(dummy_entry, 0),
        };
        let _c = crate::load_image_path(&exe, None, "C:\\PLAYFATE.EXE");
        assert!(
            state().hw.counter_cursor,
            "a real-mode program's loader takes the opt-in"
        );
    });
}

/// THESEUS_X87_PC=1 reaches a real-mode program as THESEUS_DOS_COUNTER_CURSOR does
/// (flat::setup_bios; deusex-web issue 2792): x87 precision control honoured.
#[test]
fn the_x87_precision_control_opt_in_reaches_a_real_mode_program() {
    run(|| {
        let exe = runtime::EXEData {
            image_base: 0x2100 << 4,
            resources: 0..0,
            blocks: runtime::CodeMap::EMPTY,
            funcs: runtime::CodeMap::EMPTY,
            init: |_, _, _| {},
            entry_point: runtime::Cont(dummy_entry, 0),
        };
        let was = runtime::x87_pc_on();
        {
            let _var = EnvVar::set("THESEUS_X87_PC", "1");
            let _c = crate::load_image_path(&exe, None, "C:\\PLAYFATE.EXE");
            assert!(
                runtime::x87_pc_on(),
                "a real-mode program's loader takes the opt-in"
            );
        }
        runtime::set_x87_pc(was);
    });
}

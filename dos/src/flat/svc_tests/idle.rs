//! Idle detection (flat/idle.rs, issue 1867): a program that only polls (int 16h 01h finding no
//! key, int 33h 0003h, 3DAh) waits for the next interrupt instead of spinning; int 28h and
//! int 2Fh 1680h (RBIL: DOS idle; release the time slice, AL = 00h when supported) wait at once.
//! Work between polls (a port write, a file read, a frame) is not a spin.

use std::time::{Duration, Instant};

use super::*;
use crate::flat::bios::{int2f, int16, int33};
use crate::flat::idle;

/// Poll with `f` for `ms` of wall time: how many polls ran.
fn spin(c: &mut Context, ms: u64, mut f: impl FnMut(&mut Context)) -> u32 {
    let start = Instant::now();
    let mut n = 0u32;
    while start.elapsed() < Duration::from_millis(ms) {
        f(c);
        n += 1;
    }
    n
}

#[test]
fn key_and_mouse_polls_wait_after_a_spin() {
    run(|| {
        let mut c = ctx();
        runtime::dos::set_if(true);
        idle::take_waits();
        let n = spin(&mut c, 30, |c| {
            c.cpu.regs.set_ax(0x0100);
            int16(c);
        });
        let waits = idle::take_waits();
        assert!(zf(&c), "no key");
        // Spinning flat out would make hundreds of thousands of calls in 30 ms.
        assert!(waits > 5 && n < 20_000, "{n} polls, {waits} waits");
        let n = spin(&mut c, 30, |c| {
            c.cpu.regs.set_ax(0x0003);
            int33(c);
        });
        let waits = idle::take_waits();
        assert!(waits > 5 && n < 20_000, "{n} mouse polls, {waits} waits");
    });
}

#[test]
fn port_writes_between_polls_are_work() {
    run(|| {
        let mut c = ctx();
        runtime::dos::set_if(true);
        idle::take_waits();
        // Duke's palette: a DAC write between two 3DAh polls, for 10 ms.
        spin(&mut c, 10, |c| {
            crate::flat::hw::port_in(c, 0x3da, 8);
            crate::flat::hw::port_out(c, 0x3c9, 8, 0x20);
        });
        assert_eq!(idle::take_waits(), 0);
    });
}

#[test]
fn no_wait_with_interrupts_off() {
    run(|| {
        let mut c = ctx();
        runtime::dos::set_if(false);
        idle::take_waits();
        spin(&mut c, 5, |c| {
            c.cpu.regs.set_ax(0x0100);
            int16(c);
        });
        runtime::dos::set_if(true);
        assert_eq!(idle::take_waits(), 0);
    });
}

#[test]
fn int28_and_1680_yield_at_once() {
    run(|| {
        let mut c = ctx();
        runtime::dos::set_if(true);
        idle::take_waits();
        c.cpu.regs.set_ax(0x1680);
        int2f(&mut c);
        assert_eq!(c.cpu.regs.get_al(), 0, "supported");
        crate::flat::interrupt(&mut c, 0x28, 0);
        assert_eq!(idle::take_waits(), 2);
    });
}

/// Clock polls (3DAh, the PIT's counters) don't wait after the first and after a mode set: a
/// speed calibration counts them (review of 1867: Duke's 3DAh reads fell from ~325k/s to ~19k/s).
#[test]
fn clock_polls_dont_wait_while_calibrating() {
    run(|| {
        let mut c = ctx();
        runtime::dos::set_if(true);
        let poll_3da = |c: &mut Context| {
            crate::flat::hw::port_in(c, 0x3da, 8);
        };
        let poll_pit = |c: &mut Context| {
            crate::flat::hw::port_in(c, 0x40, 8);
        };
        idle::mode_set();
        idle::take_waits();
        spin(&mut c, 20, poll_3da);
        spin(&mut c, 20, poll_pit);
        assert_eq!(idle::take_waits(), 0, "calibrating");
        idle::end_calibration();
        let n = spin(&mut c, 30, poll_pit);
        let waits = idle::take_waits();
        assert!(waits > 5, "{n} PIT polls, {waits} waits");
        spin(&mut c, 50, poll_3da);
        assert!(idle::take_waits() > 5, "3DAh");
        // A mode set opens the window again.
        c.cpu.regs.set_ax(0x0013);
        crate::flat::bios::int10(&mut c);
        spin(&mut c, 20, poll_pit);
        assert_eq!(idle::take_waits(), 0, "after a mode set");
        // So does a VBE mode set (4F02h), but not one that fails (no such mode).
        idle::end_calibration();
        c.cpu.regs.set_ax(0x4f02);
        c.cpu.regs.set_bx(0x01ff);
        crate::flat::bios::int10(&mut c);
        // VBE 2.0: AL=4Fh (supported), AH=01h (the call failed).
        assert_eq!(c.cpu.regs.get_ax(), 0x014f, "no mode 1FFh");
        let n = spin(&mut c, 30, poll_pit);
        let waits = idle::take_waits();
        assert!(
            waits > 5,
            "after a failed VBE mode set: {n} PIT polls, {waits} waits"
        );
        c.cpu.regs.set_ax(0x4f02);
        c.cpu.regs.set_bx(0x4101);
        crate::flat::bios::int10(&mut c);
        assert_eq!(c.cpu.regs.get_ax(), 0x004f);
        spin(&mut c, 20, poll_pit);
        assert_eq!(idle::take_waits(), 0, "after a VBE mode set");
    });
}

/// 3DAh bit 0 (review of 1867): a program counting scan lines from the retrace's end, after a
/// spin on 3DAh, isn't slept at each line: the lines the budget covers (idle.rs LINES, 120)
/// take what they take without waiting.
#[test]
fn counting_scan_lines_after_the_retrace_doesnt_wait() {
    run(|| {
        let mut c = ctx();
        runtime::dos::set_if(true);
        idle::end_calibration();
        let read = |c: &mut Context| crate::flat::hw::port_in(c, 0x3da, 8) as u8;
        // A spin on the retrace (waits), then to the end of a retrace.
        spin(&mut c, 30, |c| {
            read(c);
        });
        while read(&mut c) & 8 == 0 {}
        while read(&mut c) & 8 != 0 {}
        let t = Instant::now();
        let mut lines = 0;
        let mut last = 0;
        while lines < 120 {
            let v = read(&mut c) & 1;
            if v == 1 && last == 0 {
                lines += 1;
            }
            last = v;
        }
        // Spinning, each line after the first few would wait up to 1 ms.
        assert!(t.elapsed() < Duration::from_millis(20), "{:?}", t.elapsed());
    });
}

/// The scan-line budget (idle.rs LINES) is 120 lines, not a frame's 480: a program still
/// polling 3DAh past it is waiting for the retrace, and its polls wait (I Have No Mouth's CPU:
/// 34-40% with 480, 24-26% with 120). Each read also moves the emulated beam a pulse (hw.rs
/// Retrace::status), so 470 lines are ~3800 reads; paced at 1 us, the ~2800 past line 120 are
/// a spin of a few ms (idle.rs: 500 us), all before the next retrace. take_waits resets the
/// streak, so it is read once, after the loop.
#[test]
fn polling_past_the_scan_line_budget_waits() {
    run(|| {
        let mut c = ctx();
        runtime::dos::set_if(true);
        idle::end_calibration();
        let read = |c: &mut Context| {
            let t = Instant::now();
            let v = crate::flat::hw::port_in(c, 0x3da, 8) as u8;
            while t.elapsed() < Duration::from_micros(1) {}
            v
        };
        spin(&mut c, 30, |c| {
            read(c);
        });
        while read(&mut c) & 8 == 0 {}
        while read(&mut c) & 8 != 0 {}
        idle::take_waits();
        let (mut lines, mut last) = (0, 0);
        while lines < 120 {
            let v = read(&mut c) & 1;
            if v == 1 && last == 0 {
                lines += 1;
            }
            last = v;
        }
        assert_eq!(idle::take_waits(), 0, "within the budget");
        while lines < 470 {
            let v = read(&mut c);
            if v & 8 != 0 {
                break;
            }
            if v & 1 == 1 && last == 0 {
                lines += 1;
            }
            last = v & 1;
        }
        assert!(
            idle::take_waits() > 0,
            "polled to line {lines} without a wait"
        );
    });
}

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

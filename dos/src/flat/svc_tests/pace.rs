//! Frame pacing (flat/pace.rs) and the timer interrupt. Issue 1525: a frame is found at the
//! program's first call after its frame copy, which is inside the code that drew the frame. X-COM
//! locks its timer handler's mouse read around that copy ([461390]); with the wait for the next
//! refresh there, every tick it delivered found the lock and no click landed. The wait is owed
//! until the program has left that function (or MAX_DEFER calls), and delivers as before there:
//! every tick, in order, none lost.
//!
//! Issue 1941: these run on the test clock (idle.rs clock_ns), the PIT with them, so that how
//! fast the machine runs them (load, coverage instrumentation) doesn't decide what they see: the
//! code between two waits takes no time, and a wait moves the clock on by what it waits.

use super::*;
use crate::flat::idle;
use runtime::{Cont, ContFn};

/// The program's timer handler (int 08h): counts ticks at 3900h, those that found the "lock"
/// at 3904h set at 3908h, and logs the program's time (guest ms) of each at 3A00h on.
fn pm_tick(ctx: &mut Context) -> Cont {
    let n = ctx.memory.read::<u32>(0x3900);
    if n < 64 {
        let ms = state().hw.pit.guest_ms();
        ctx.memory.write::<u32>(0x3a00 + n * 4, ms);
    }
    ctx.memory.write::<u32>(0x3900, n + 1);
    if ctx.memory.read::<u32>(0x3904) != 0 {
        let locked = ctx.memory.read::<u32>(0x3908);
        ctx.memory.write::<u32>(0x3908, locked + 1);
    }
    ctx.pop32();
    ctx.pop32(); // cs
    ctx.pop32(); // eflags
    Cont(Context::return_from_x86, 0)
}

const PM_TICK: u32 = 0x40_0400;

static BLOCKS: [(u32, ContFn); 2] = [
    (PM_TICK, pm_tick),
    (runtime::RETURN_FROM_X86_ADDR32, Context::return_from_x86),
];

/// A context whose timer runs at `divisor` (PIT_HZ / divisor a second) into pm_tick, IRQ0
/// unmasked, interrupts on, the pace primed (the next frame waits a whole interval); the pace
/// and the PIT on the same test clock.
fn timer_ctx(divisor: u16) -> Context {
    // DUE_NS starts at zero. Start past the first frame interval so priming
    // never waits or leaves ticks that could be mistaken for the next frame's.
    const START_NS: u64 = 1_000_000_000;
    idle::set_test_clock(Some(START_NS));
    idle::set_pit_on_test_clock(true);
    let mut c = ctx_with(&BLOCKS);
    crate::flat::setup_bios(&mut c.memory);
    c.cpu.regs.ss = SEL_DATA;
    c.cpu.regs.esp = 0x2_0000;
    runtime::interrupt::set_handler(super::super::serve_interrupts);
    runtime::dos::set_if(true);
    state().pm_vectors[8] = (crate::flat::SEL_CODE, PM_TICK);
    super::super::hw::port_out(&mut c, 0x43, 8, 0x34);
    super::super::hw::port_out(&mut c, 0x40, 8, (divisor & 0xff) as u32);
    super::super::hw::port_out(&mut c, 0x40, 8, (divisor >> 8) as u32);
    super::super::hw::port_out(&mut c, 0x21, 8, 0xfe);
    // A frame now, its wait done: the next one waits for the whole interval.
    super::super::pace::frames_done(&mut c, 1);
    c.cpu.regs.esp = 0x2_0100;
    returned(&mut c);
    assert_eq!(idle::clock_ns(), START_NS, "priming waited a frame");
    c.cpu.regs.esp = 0x2_0000;
    for a in (0x3900..0x3b00).step_by(4) {
        c.memory.write::<u32>(a, 0);
    }
    c
}

/// The function the trampoline entered returned (Context::enter_func: the interrupt that
/// runtime::interrupt::request_after_return asked for), and the trampoline serves it.
fn returned(c: &mut Context) {
    runtime::interrupt::request();
    runtime::interrupt::serve(c);
}

/// The program's time at each tick delivered: consecutive, none skipped (a tick is `ms` apart;
/// the guest clock rounds down, so one step may read a millisecond short or long).
fn assert_consecutive(c: &Context, n: u32, ms: u32) {
    let at = |i: u32| c.memory.read::<u32>(0x3a00 + i * 4);
    for i in 1..n.min(64) {
        let step = at(i).wrapping_sub(at(i - 1));
        assert!(
            (ms - 1..=ms + 1).contains(&step),
            "tick {i}: {step} ms after the one before, not {ms}: one lost or out of order"
        );
    }
}

/// The frame is found in a function that holds the lock (X-COM's flip, at its call after the
/// copy): no wait and no tick there, nor at its next calls while it stays in that function; the
/// wait comes once it has returned and unlocked, and the ticks it delivers find the lock clear.
/// (150 Hz: two or three ticks in a frame's wait.)
#[test]
fn a_frame_wait_comes_after_the_function_that_drew_the_frame() {
    run(|| {
        let mut c = timer_ctx(7954);
        c.memory.write::<u32>(0x3904, 1);
        let start = idle::clock_ns();
        super::super::pace::frames_done(&mut c, 1);
        // Its next call, still in that function (a call returned: ESP 4 higher).
        c.cpu.regs.esp = 0x2_0004;
        returned(&mut c);
        // Neither the pace nor the PIT moves between waits on this clock.
        assert_eq!(idle::clock_ns(), start, "waited inside the function");
        assert_eq!(c.memory.read::<u32>(0x3908), 0, "a tick found the lock");
        // It unlocks and returns: the wait, with the ticks, at its caller's next call.
        c.memory.write::<u32>(0x3904, 0);
        c.cpu.regs.esp = 0x2_0020;
        returned(&mut c);
        let waited = idle::clock_ns() - start;
        assert!(waited >= 10_000_000, "a frame's wait: {waited} ns");
        let n = c.memory.read::<u32>(0x3900);
        assert!(n >= 1, "the ticks that came due: {n}");
        assert_eq!(
            c.memory.read::<u32>(0x3908),
            0,
            "none in the wait found the lock"
        );
        assert_consecutive(&c, n, 7);
        assert_eq!(c.cpu.regs.esp, 0x2_0020);
    });
}

/// A program that copies its frames from its main loop never leaves that function: the wait
/// comes after MAX_DEFER of its calls.
#[test]
fn a_frame_wait_is_deferred_for_a_bounded_number_of_calls() {
    run(|| {
        let mut c = timer_ctx(7954);
        super::super::pace::frames_done(&mut c, 1);
        let start = idle::clock_ns();
        for call in 1..=64 {
            returned(&mut c);
            assert_eq!(idle::clock_ns(), start, "waited on return {call}");
        }
        returned(&mut c);
        let waited = idle::clock_ns() - start;
        assert!(waited >= 10_000_000, "a frame's wait: {waited} ns");
    });
}

/// A fast timer (500 Hz: eight ticks a frame): every tick in the wait reaches the program, in
/// order, none lost.
#[test]
fn a_fast_timer_loses_no_tick_in_a_frame_wait() {
    run(|| {
        let mut c = timer_ctx(2386);
        let before = state().hw.pit.delivered;
        let start = idle::clock_ns();
        super::super::pace::frames_done(&mut c, 1);
        c.cpu.regs.esp = 0x2_0020;
        returned(&mut c);
        let elapsed = idle::clock_ns() - start;
        let n = c.memory.read::<u32>(0x3900);
        assert!(n >= 1, "ticks delivered in the wait");
        assert_eq!(
            state().hw.pit.delivered - before,
            n as u64 * 2386,
            "each tick the program's time advanced is one the handler ran for"
        );
        // The divisor was loaded exactly on a whole second. Count every
        // complete PIT period, including the last one before the refresh.
        let due = elapsed * 1_193_182 / 1_000_000_000 / 2386;
        assert_eq!(u64::from(n), due, "ticks due during the frame wait");
        assert_consecutive(&c, n, 2);
    });
}

/// A frame a test finished and never took (a VBE 4F07 flip, a watched copy) is not the next
/// test's: each starts with no frame pending and no copy watched. A stale one was found at the
/// pace tests' first call and owed a wait their own frame then waited inside the function
/// (issue 1990).
#[test]
fn a_frame_left_by_one_test_is_not_found_in_the_next() {
    run(|| {
        runtime::dos::watch_frame_copies(0xa0000, 16000);
        runtime::dos::note_frame();
    });
    run(|| {
        assert_eq!(runtime::dos::take_frames(), 0, "a frame left from before");
        runtime::dos::copied(0xa0000, 64000);
        assert_eq!(runtime::dos::take_frames(), 0, "a copy watched from before");
    });
}

/// Issue 1525 again: a native window waits for the display when it shows a frame; that wait too
/// comes after the function that drew the frame. A program (80 Hz timer) whose flip holds the
/// lock, 300 frames, on displays that refresh at any time against the pace's own 60 Hz: the
/// handler finds the lock clear at least every fourth tick, whether the program makes one call
/// outside the lock between two flips or several.
#[test]
fn ticks_find_the_lock_clear_however_the_display_waits() {
    for calls_outside in [1u32, 4] {
        for phase in 0..8u64 {
            run(move || {
                let mut c = timer_ctx(14915);
                state().vga.set_mode(0x13, true, &mut c.memory);
                let period = 16_666_667;
                idle::set_test_display(Some((phase * period / 8, period)));
                let (mut ticks, mut locked, mut stretch, mut longest) = (0, 0, 0, 0);
                let mut seen = |c: &Context| {
                    let (t, l) = (c.memory.read::<u32>(0x3900), c.memory.read::<u32>(0x3908));
                    if t != ticks {
                        stretch = if l - locked == t - ticks {
                            stretch + t - ticks
                        } else {
                            0
                        };
                        longest = longest.max(stretch);
                    }
                    (ticks, locked) = (t, l);
                };
                for frame in 0..300u32 {
                    // Its flip: lock, copy a new picture, and the call where the frame is found.
                    c.memory.write::<u32>(0x3904, 1);
                    c.cpu.regs.esp = 0x2_0000;
                    c.memory.write::<u32>(0xa_0000, frame);
                    idle::advance_test_clock(200_000);
                    runtime::dos::note_frame();
                    runtime::interrupt::serve(&mut c);
                    seen(&c);
                    // A call in it returns; it unlocks and returns to the main loop.
                    c.cpu.regs.esp = 0x2_0004;
                    returned(&mut c);
                    seen(&c);
                    c.memory.write::<u32>(0x3904, 0);
                    c.cpu.regs.esp = 0x2_0020;
                    for _ in 0..calls_outside {
                        idle::advance_test_clock(100_000);
                        returned(&mut c);
                        seen(&c);
                    }
                }
                idle::set_test_display(None);
                state().vga.set_mode(3, true, &mut c.memory);
                assert!(ticks > 300, "{ticks} ticks in 300 frames");
                assert!(
                    longest <= 3,
                    "{longest} ticks in a row found the lock (display phase {phase}/8)"
                );
            });
        }
    }
}

/// A frame found in a function the program then waits in (a menu drawn once, no call returns):
/// the poll shows it once it is overdue, though the wait it owes is never served.
#[test]
fn a_frame_whose_function_never_returns_is_shown_by_the_poll() {
    run(|| {
        let mut c = timer_ctx(14915);
        state().vga.set_mode(0x13, true, &mut c.memory);
        // Showing a frame moves the test clock on to the display's refresh.
        let start = idle::clock_ns();
        idle::set_test_display(Some((start + 1_000_000, 16_666_667)));
        c.memory.write::<u32>(0xa_0000, 1);
        super::super::pace::frames_done(&mut c, 1);
        assert_eq!(idle::clock_ns(), start, "shown where it was drawn");
        // The overdue time is the host's.
        std::thread::sleep(std::time::Duration::from_millis(30));
        super::super::hw::poll_host(&mut c);
        assert!(idle::clock_ns() > start, "never shown");
        idle::set_test_display(None);
        state().vga.set_mode(3, true, &mut c.memory);
    });
}

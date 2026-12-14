//! PulseEvent releases the threads blocked on the event at that moment (all of them for a
//! manual-reset event, one for an auto-reset event) and leaves it reset (MS docs: PulseEvent;
//! Wine: server/event.c pulse_event -> wake_up(obj, !manual_reset), then reset). Issue 1738:
//! a waiter woken by the set hadn't queued for its turn yet, so the reset came first and it
//! slept on.

use super::*;
use crate::kernel32::{init_state, lock};
use crate::test_util::{context_of, in_own_process};

const MAIN: u32 = 1;

fn watchdog(secs: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(secs));
        eprintln!("deadlocked");
        std::process::exit(3);
    });
}

/// The main thread waits (5 s); a second thread pulses the event once the main thread is
/// blocked. The wait must end with the event, and the event is reset after.
fn pulse_wakes_a_blocked_waiter(manual: bool) {
    watchdog(30);
    let mut ctx = context_of(0x20_0000);
    init_state(0, 0..0);
    lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    lock().next_thread_id = 3;
    let ctx = &mut ctx;
    ctx.thread_id = MAIN;
    let ev = CreateEventA(ctx, Ptr::new(0), manual, false, Ptr::new(0));
    crate::gil::first_thread();
    let ticket = crate::gil::thread_created();
    let t = std::thread::spawn(move || {
        crate::gil::thread_body(ticket, || {
            let mut worker = context_of(0x20_0000);
            worker.thread_id = 2;
            // Let the main thread block in its wait first.
            crate::gil::blocking(|| std::thread::sleep(std::time::Duration::from_millis(300)));
            assert!(PulseEvent(&mut worker, ev));
        })
    });
    assert_eq!(WaitForSingleObject(ctx, ev, 5000), WAIT_OBJECT_0);
    crate::gil::blocking(|| t.join().unwrap());
    assert_eq!(WaitForSingleObject(ctx, ev, 0), WAIT_TIMEOUT);
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn pulse_wakes_a_manual_reset_waiter() {
    in_own_process(
        concat!(module_path!(), "::pulse_wakes_a_manual_reset_waiter"),
        || pulse_wakes_a_blocked_waiter(true),
    );
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn pulse_wakes_an_auto_reset_waiter() {
    in_own_process(
        concat!(module_path!(), "::pulse_wakes_an_auto_reset_waiter"),
        || pulse_wakes_a_blocked_waiter(false),
    );
}

/// With nobody waiting, a pulse only leaves the event reset.
#[test]
fn pulse_with_no_waiter_leaves_it_reset() {
    in_own_process(
        concat!(module_path!(), "::pulse_with_no_waiter_leaves_it_reset"),
        || {
            let mut ctx = context_of(0x20_0000);
            init_state(0, 0..0);
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), true, true, Ptr::new(0));
            assert!(PulseEvent(ctx, ev));
            assert_eq!(WaitForSingleObject(ctx, ev, 0), WAIT_TIMEOUT);
        },
    );
}

/// Whether the wait `w` on [ev] takes a pulse now.
fn takes(w: &PulseWait, ev: HANDLE) -> bool {
    let mut k = lock();
    k.objects.get_mut(ev).is_some_and(|o| w.take(0, o))
}

/// Two pulses of an auto-reset event with two threads waiting release both: each pulse wakes
/// one (Wine: server/event.c pulse_event -> wake_up(obj, 1) per pulse), however late the
/// waiters get their turn. The second pulse used to overwrite the first's release.
#[test]
fn two_auto_pulses_release_two_waiters() {
    in_own_process(
        concat!(module_path!(), "::two_auto_pulses_release_two_waiters"),
        || {
            let mut ctx = context_of(0x20_0000);
            init_state(0, 0..0);
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            let w1 = PulseWait::begin(&[ev], false, INFINITE);
            let w2 = PulseWait::begin(&[ev], false, INFINITE);
            assert!(PulseEvent(ctx, ev));
            assert!(PulseEvent(ctx, ev));
            assert!(takes(&w1, ev));
            assert!(takes(&w2, ev));
            drop((w1, w2));
        },
    );
}

/// A pulse owed to a waiter that left without it (another handle ended its wait) isn't kept
/// for later waiters: one later auto-reset pulse releases one of two new waiters.
#[test]
fn an_untaken_pulse_isnt_kept() {
    in_own_process(
        concat!(module_path!(), "::an_untaken_pulse_isnt_kept"),
        || {
            let mut ctx = context_of(0x20_0000);
            init_state(0, 0..0);
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            let w1 = PulseWait::begin(&[ev], false, INFINITE);
            let w2 = PulseWait::begin(&[ev], false, INFINITE);
            assert!(PulseEvent(ctx, ev));
            drop((w1, w2));
            let w3 = PulseWait::begin(&[ev], false, INFINITE);
            let w4 = PulseWait::begin(&[ev], false, INFINITE);
            assert!(PulseEvent(ctx, ev));
            assert!(takes(&w3, ev));
            assert!(!takes(&w4, ev));
            drop((w3, w4));
        },
    );
}

/// A manual-reset pulse releases every waiter, twice over too.
#[test]
fn manual_pulses_release_every_waiter() {
    in_own_process(
        concat!(module_path!(), "::manual_pulses_release_every_waiter"),
        || {
            let mut ctx = context_of(0x20_0000);
            init_state(0, 0..0);
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0));
            let w1 = PulseWait::begin(&[ev], false, INFINITE);
            let w2 = PulseWait::begin(&[ev], false, INFINITE);
            assert!(PulseEvent(ctx, ev));
            assert!(PulseEvent(ctx, ev));
            assert!(takes(&w1, ev));
            assert!(takes(&w2, ev));
            drop((w1, w2));
        },
    );
}

/// A pulse, then an APC queued to the waiting thread: the pulse released the wait first
/// (Wine: pulse_event's wake_up ends the wait with STATUS_WAIT_0; the APC stays queued for the
/// next alertable wait, server/thread.c check_wait looks at the objects before other_checks).
/// It used to see the APC first and lose the pulse.
#[test]
fn an_alertable_wait_takes_its_pulse_before_an_apc() {
    in_own_process(
        concat!(
            module_path!(),
            "::an_alertable_wait_takes_its_pulse_before_an_apc"
        ),
        || {
            use crate::test_util::{CALLBACK_A, ON_CALLBACK};
            let mut ctx = context_of(0x20_0000);
            init_state(0, 0..0);
            let ctx = &mut ctx;
            ctx.thread_id = MAIN;
            let ran = std::rc::Rc::new(std::cell::Cell::new(0));
            let seen = ran.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |_, _, _| seen.set(seen.get() + 1)))
            });
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            let w = PulseWait::begin(&[ev], false, 1000);
            assert!(PulseEvent(ctx, ev));
            crate::kernel32::queue(MAIN, CALLBACK_A, vec![0; 5]);
            let held = WaitRefs::take(&[ev]);
            let r = wait_handles_held(ctx, &[ev], false, 1000, true, held, Some(&w));
            drop(w);
            assert_eq!(r, WAIT_OBJECT_0);
            assert_eq!(ran.get(), 0);
            assert_eq!(
                crate::kernel32::SleepEx(ctx, 0, true),
                crate::kernel32::WAIT_IO_COMPLETION
            );
            assert_eq!(ran.get(), 1);
        },
    );
}

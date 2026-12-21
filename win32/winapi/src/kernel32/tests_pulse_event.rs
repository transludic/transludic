//! PulseEvent releases the threads blocked on the event at that moment (all of them for a
//! manual-reset event, one for an auto-reset event) and leaves it reset (MS docs: PulseEvent;
//! Wine: server/event.c event_op PULSE_EVENT -> set_event -> wake_up(obj, !manual), then reset). Issue 1738:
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

/// The main thread waits; a second thread pulses the event once the main thread is blocked.
/// The wait must end with the event, and the event is reset after. The wait's timeout (90 s) is
/// past the second thread's 60 s hang guard, and the watchdog past both, so on a loaded machine
/// neither cuts the other short (issue 2569; the wait was 20 s, the watchdog 30 s).
fn pulse_wakes_a_blocked_waiter(manual: bool) {
    watchdog(120);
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
            // Once the main thread is blocked in its wait (registered on the event; issue 2133:
            // a fixed sleep assumed it, and a pulse before it blocks is lost).
            // The 60 s bound is only a hang guard: a loaded machine may be slow to run the main
            // thread into its wait (issue 2569).
            let end = std::time::Instant::now() + std::time::Duration::from_secs(60);
            let mut blocked = false;
            while std::time::Instant::now() < end {
                if super::test_event_waiters(ev).contains(&MAIN) {
                    blocked = true;
                    break;
                }
                crate::gil::blocking(|| std::thread::sleep(std::time::Duration::from_millis(10)));
            }
            assert!(
                blocked,
                "the main thread never blocked on the event in 60 s"
            );
            assert!(PulseEvent(&mut worker, ev));
        })
    });
    assert_eq!(WaitForSingleObject(ctx, ev, 90_000), WAIT_OBJECT_0);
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

/// Thread `tid`'s registration as a waiter on `hs` (as a blocked wait makes).
fn waiter(tid: u32, hs: &[HANDLE]) -> EventWaiter<'_> {
    let w = EventWaiter::new(tid, hs);
    w.register(&mut lock());
    w
}

/// Whether event `ev` released thread `tid` (handed it a grant); takes the grant.
fn takes(tid: u32, ev: HANDLE) -> bool {
    match lock().objects.get_mut(ev) {
        Some(Object::Event(e)) => e.take_grant(tid).is_some(),
        _ => false,
    }
}

/// Whether `ev` is signalled (a zero wait by a thread that isn't waiting on it).
fn signalled(ctx: &mut Context, ev: HANDLE) -> bool {
    WaitForSingleObject(ctx, ev, 0) == WAIT_OBJECT_0
}

/// Two pulses of an auto-reset event with two threads waiting release both: each pulse wakes
/// one (Wine: server/event.c PULSE_EVENT -> set_event wakes the first waiter, whose wait resets
/// it), however late the waiters get their turn. The second pulse used to overwrite the first's
/// release.
#[test]
fn two_auto_pulses_release_two_waiters() {
    in_own_process(
        concat!(module_path!(), "::two_auto_pulses_release_two_waiters"),
        || {
            let mut ctx = context_of(0x20_0000);
            init_state(0, 0..0);
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            let hs = [ev];
            let (w1, w2) = (waiter(21, &hs), waiter(22, &hs));
            assert!(PulseEvent(ctx, ev));
            assert!(PulseEvent(ctx, ev));
            assert!(takes(21, ev));
            assert!(takes(22, ev));
            drop((w1, w2));
            assert!(!signalled(ctx, ev));
        },
    );
}

/// A pulse released a waiter that left without claiming it (MsgWaitForMultipleObjects returned
/// for its queue): the release isn't handed back or kept for later waiters, and the event stays
/// reset. One later auto-reset pulse releases one of two new waiters.
#[test]
fn an_untaken_pulse_isnt_kept() {
    in_own_process(
        concat!(module_path!(), "::an_untaken_pulse_isnt_kept"),
        || {
            let mut ctx = context_of(0x20_0000);
            init_state(0, 0..0);
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            let hs = [ev];
            let (w1, w2) = (waiter(21, &hs), waiter(22, &hs));
            assert!(PulseEvent(ctx, ev));
            drop((w1, w2));
            assert!(!signalled(ctx, ev), "a pulse leaves nothing signalled");
            let (w3, w4) = (waiter(23, &hs), waiter(24, &hs));
            assert!(PulseEvent(ctx, ev));
            assert!(takes(23, ev));
            assert!(!takes(24, ev));
            drop((w3, w4));
            assert!(!signalled(ctx, ev));
        },
    );
}

/// Unlike a pulse's, a SetEvent signal handed to a waiter that left without claiming it goes
/// back to the event: to the next waiter (main's hand-back, EventWaiter's drop).
#[test]
fn an_untaken_set_is_handed_on() {
    in_own_process(
        concat!(module_path!(), "::an_untaken_set_is_handed_on"),
        || {
            let mut ctx = context_of(0x20_0000);
            init_state(0, 0..0);
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            let hs = [ev];
            let (w1, w2) = (waiter(21, &hs), waiter(22, &hs));
            assert!(SetEvent(ctx, ev));
            drop(w1);
            assert!(takes(22, ev));
            drop(w2);
            assert!(!signalled(ctx, ev));
        },
    );
}

/// A manual-reset pulse releases every waiter, once, and leaves the event reset.
#[test]
fn manual_pulses_release_every_waiter() {
    in_own_process(
        concat!(module_path!(), "::manual_pulses_release_every_waiter"),
        || {
            let mut ctx = context_of(0x20_0000);
            init_state(0, 0..0);
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0));
            let hs = [ev];
            let (w1, w2) = (waiter(21, &hs), waiter(22, &hs));
            assert!(PulseEvent(ctx, ev));
            assert!(PulseEvent(ctx, ev));
            assert!(!signalled(ctx, ev));
            assert!(takes(21, ev));
            assert!(takes(22, ev));
            assert!(!takes(21, ev), "one release per wait");
            drop((w1, w2));
            assert!(!signalled(ctx, ev));
        },
    );
}

/// A suspended waiter misses a pulse (Wine: server/thread.c check_wait fails for a suspended
/// thread, and the event is reset before it is resumed); it stays registered for the next one.
#[test]
fn a_suspended_waiter_misses_the_pulse() {
    in_own_process(
        concat!(module_path!(), "::a_suspended_waiter_misses_the_pulse"),
        || {
            let mut ctx = context_of(0x20_0000);
            init_state(0, 0..0);
            let ctx = &mut ctx;
            ctx.thread_id = MAIN;
            let ev = CreateEventA(ctx, Ptr::new(0), true, false, Ptr::new(0));
            let t = lock().objects.add(Object::thread(22, false));
            let hs = [ev];
            let (w1, w2) = (waiter(21, &hs), waiter(22, &hs));
            assert_eq!(crate::kernel32::SuspendThread(ctx, t), 0);
            assert!(PulseEvent(ctx, ev));
            assert!(takes(21, ev));
            assert!(!takes(22, ev), "the suspended waiter isn't released");
            assert_eq!(crate::kernel32::ResumeThread(ctx, t), 1);
            assert!(PulseEvent(ctx, ev));
            assert!(takes(22, ev), "still waiting: the next pulse releases it");
            drop((w1, w2));
        },
    );
}

/// A pulse, then an APC queued to the waiting thread: the pulse released the wait first
/// (Wine: event_op PULSE_EVENT's wake_up ends the wait with STATUS_WAIT_0; the APC stays queued for the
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
            let hs = [ev];
            let w = waiter(MAIN, &hs);
            assert!(PulseEvent(ctx, ev));
            crate::kernel32::queue(MAIN, CALLBACK_A, vec![0; 5]);
            let held = WaitRefs::take(&hs);
            let r = wait_handles_held(ctx, &hs, false, 1000, true, held, Some(&w));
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

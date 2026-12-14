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

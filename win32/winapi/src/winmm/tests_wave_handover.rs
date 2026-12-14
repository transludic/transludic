//! The WOM_DONE hand-over (wave_handover, issue 1648), driven through its seams with no clock or
//! thread: `pending` is a scripted event state, `sleep_1ms` counts steps. Expected values are
//! the bounds the hand-over promises (Windows releases a blocked waiter on the first set; the
//! mixer must not wait more than one pass), not our output.

use super::wave_handover::{HandOver, PASS_CAP_MS, Waited, report};
use std::cell::{Cell, RefCell};

#[test]
fn an_event_already_taken_is_not_waited_on() {
    let mut h = HandOver::default();
    let mut budget = PASS_CAP_MS;
    let sleeps = Cell::new(0);
    assert_eq!(
        h.wait(&mut budget, || false, || sleeps.set(sleeps.get() + 1)),
        Waited::No
    );
    assert_eq!((sleeps.get(), budget), (0, PASS_CAP_MS));
}

#[test]
fn waits_until_the_program_takes_the_set() {
    let mut h = HandOver::default();
    let mut budget = PASS_CAP_MS;
    let sleeps = Cell::new(0u32);
    // Still set for the first check and two sleeps, taken after the third.
    let w = h.wait(
        &mut budget,
        || sleeps.get() < 3,
        || sleeps.set(sleeps.get() + 1),
    );
    assert_eq!(w, Waited::Taken);
    assert_eq!((sleeps.get(), budget), (3, PASS_CAP_MS - 3));
    assert!(!h.gave_up());
}

#[test]
fn never_taken_gives_up_for_the_open() {
    let mut h = HandOver::default();
    let mut budget = PASS_CAP_MS;
    let sleeps = Cell::new(0u32);
    assert_eq!(
        h.wait(&mut budget, || true, || sleeps.set(sleeps.get() + 1)),
        Waited::TimedOut
    );
    assert_eq!((sleeps.get(), budget), (PASS_CAP_MS, 0));
    assert!(h.gave_up());
    // The next pass: a fresh budget, but this open no longer waits.
    let mut budget = PASS_CAP_MS;
    assert_eq!(
        h.wait(&mut budget, || true, || sleeps.set(sleeps.get() + 1)),
        Waited::No
    );
    assert_eq!((sleeps.get(), budget), (PASS_CAP_MS, PASS_CAP_MS));
}

#[test]
fn one_pass_waits_at_most_the_cap_in_total() {
    let mut h = HandOver::default();
    let mut budget = PASS_CAP_MS;
    let sleeps = Cell::new(0u32);
    // Each hand-over is taken after 20 sleeps; the third has only 10 left and runs out.
    for want in [Waited::Taken, Waited::Taken, Waited::OutOfBudget] {
        let start = sleeps.get();
        let w = h.wait(
            &mut budget,
            || sleeps.get() - start < 20,
            || sleeps.set(sleeps.get() + 1),
        );
        assert_eq!(w, want);
    }
    assert_eq!(sleeps.get(), PASS_CAP_MS);
    // Running out after the program took earlier sets isn't giving up.
    assert!(!h.gave_up());
    // A spent budget is not a timeout: the open keeps waiting in later passes.
    let mut h = HandOver::default();
    let mut budget = 0;
    assert_eq!(
        h.wait(&mut budget, || true, || panic!("no sleep")),
        Waited::No
    );
    assert!(!h.gave_up());
}

#[test]
fn report_marks_all_then_hands_over_between_sends() {
    let log = RefCell::new(Vec::new());
    report(
        &[0xa, 0xb, 0xc],
        || false,
        |a| log.borrow_mut().push(format!("mark {a:x}")),
        |a| log.borrow_mut().push(format!("send {a:x}")),
        || log.borrow_mut().push("wait".into()),
    );
    assert_eq!(
        *log.borrow(),
        [
            "mark a", "mark b", "mark c", "send a", "wait", "send b", "wait", "send c"
        ]
    );
}

#[test]
fn report_stops_once_closed() {
    let log = RefCell::new(Vec::new());
    let closed = Cell::new(false);
    report(
        &[0xa, 0xb],
        || closed.get(),
        |a| log.borrow_mut().push(format!("mark {a:x}")),
        |a| log.borrow_mut().push(format!("send {a:x}")),
        // waveOutClose during the hand-over: no WOM_DONE after its WOM_CLOSE.
        || closed.set(true),
    );
    assert_eq!(*log.borrow(), ["mark a", "mark b", "send a"]);
}

#[test]
fn only_auto_reset_events_are_pending() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::only_auto_reset_events_are_pending"),
        || {
            use crate::Ptr;
            use crate::kernel32::{CreateEventA, auto_event_is_set, init_state};
            let mut ctx = crate::test_util::context();
            init_state(0x40_0000, 0..0);
            let auto = CreateEventA(&mut ctx, Ptr::new(0), false, true, Ptr::new(0));
            let manual = CreateEventA(&mut ctx, Ptr::new(0), true, true, Ptr::new(0));
            assert_eq!(auto_event_is_set(auto), Some(true));
            assert_eq!(auto_event_is_set(manual), None);
        },
    );
}

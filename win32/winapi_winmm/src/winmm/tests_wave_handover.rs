//! The WOM_DONE hand-over (wave_handover, issue 1648), driven through its seams with no real
//! clock or thread: `pending` is a scripted event state, `now`/`sleep_1ms` a scripted clock. Expected values are
//! the bounds the hand-over promises (Windows releases a blocked waiter on the first set; the
//! mixer must not wait more than one pass), not our output.

use super::wave_handover::{COOLDOWN, HandOver, PASS_CAP_MS, Waited, report};
use std::cell::{Cell, RefCell};

/// A scripted clock: each sleep advances it by `step` ms (a slow GIL turn makes a 1 ms sleep
/// last a whole turn).
struct Clock {
    now: Cell<u32>,
    step: u32,
    sleeps: Cell<u32>,
}

impl Clock {
    fn new(step: u32) -> Self {
        Clock {
            now: Cell::new(1000),
            step,
            sleeps: Cell::new(0),
        }
    }
    fn sleep(&self) {
        self.now.set(self.now.get() + self.step);
        self.sleeps.set(self.sleeps.get() + 1);
    }
}

#[test]
fn an_event_already_taken_is_not_waited_on() {
    let mut h = HandOver::default();
    let c = Clock::new(1);
    let start = c.now.get();
    assert_eq!(
        h.wait(start, || c.now.get(), || false, || c.sleep()),
        Waited::No
    );
    assert_eq!(c.sleeps.get(), 0);
}

#[test]
fn waits_until_the_program_takes_the_set() {
    let mut h = HandOver::default();
    let c = Clock::new(1);
    let start = c.now.get();
    // Still set for the first check and two sleeps, taken after the third.
    let w = h.wait(start, || c.now.get(), || c.sleeps.get() < 3, || c.sleep());
    assert_eq!(w, Waited::Taken);
    assert_eq!(c.sleeps.get(), 3);
    assert_eq!(h.cooldown(), 0);
}

/// Each 1 ms sleep lasting a 30 ms GIL turn: the pass stops waiting once PASS_CAP_MS of
/// elapsed time has passed (one sleep), not after PASS_CAP_MS sleeps (issue 1648 review).
#[test]
fn slow_turns_bound_the_wait_by_elapsed_time() {
    let mut h = HandOver::default();
    let c = Clock::new(30);
    let start = c.now.get();
    let w = h.wait(start, || c.now.get(), || true, || c.sleep());
    assert_eq!(w, Waited::TimedOut);
    assert_eq!(c.sleeps.get(), 1);
    // The whole pass's waiting stays well under the ~46 ms host queue with 1 ms turns too.
    assert!(PASS_CAP_MS <= 23);
    let mut h = HandOver::default();
    let c = Clock::new(1);
    let start = c.now.get();
    assert_eq!(
        h.wait(start, || c.now.get(), || true, || c.sleep()),
        Waited::TimedOut
    );
    assert_eq!(c.now.get() - start, PASS_CAP_MS);
}

#[test]
fn one_pass_waits_at_most_the_cap_in_total() {
    let mut h = HandOver::default();
    let c = Clock::new(1);
    let start = c.now.get();
    // Each hand-over is taken after 4 ms; the third has only 2 ms left and runs out.
    let take_after = PASS_CAP_MS * 2 / 5;
    for want in [Waited::Taken, Waited::Taken, Waited::OutOfBudget] {
        let from = c.now.get();
        let w = h.wait(
            start,
            || c.now.get(),
            || c.now.get() - from < take_after,
            || c.sleep(),
        );
        assert_eq!(w, want);
    }
    assert_eq!(c.now.get() - start, PASS_CAP_MS);
    // Running out after the program took earlier sets isn't a timeout: no cooldown.
    assert_eq!(h.cooldown(), 0);
    // A spent budget: no sleep at all, the send goes ahead (logged faked!).
    assert_eq!(
        h.wait(start, || c.now.get(), || true, || panic!("no sleep")),
        Waited::OutOfBudget
    );
}

/// One long stall (a level load) times one hand-over out; the protection comes back, either
/// at the program's next taken set or after COOLDOWN hand-overs (issue 1648 review: before, one
/// timeout turned it off for the rest of the open).
#[test]
fn a_timeout_cools_down_then_the_protection_returns() {
    // Back on when the program takes a set.
    let mut h = HandOver::default();
    let c = Clock::new(1);
    let start = c.now.get();
    assert_eq!(
        h.wait(start, || c.now.get(), || true, || c.sleep()),
        Waited::TimedOut
    );
    assert_eq!(h.cooldown(), COOLDOWN);
    let start = c.now.get();
    assert_eq!(
        h.wait(start, || c.now.get(), || true, || panic!("no sleep")),
        Waited::CoolingDown
    );
    assert_eq!(
        h.wait(start, || c.now.get(), || false, || c.sleep()),
        Waited::No
    );
    assert_eq!(h.cooldown(), 0);
    let s = c.sleeps.get();
    assert_eq!(
        h.wait(
            start,
            || c.now.get(),
            || c.sleeps.get() < s + 2,
            || c.sleep()
        ),
        Waited::Taken
    );

    // Back on after COOLDOWN hand-overs even if the program never takes one in between.
    let mut h = HandOver::default();
    let c = Clock::new(1);
    let start = c.now.get();
    assert_eq!(
        h.wait(start, || c.now.get(), || true, || c.sleep()),
        Waited::TimedOut
    );
    for _ in 0..COOLDOWN {
        let start = c.now.get();
        assert_eq!(
            h.wait(start, || c.now.get(), || true, || panic!("no sleep")),
            Waited::CoolingDown
        );
    }
    let start = c.now.get();
    let s = c.sleeps.get();
    assert_eq!(
        h.wait(
            start,
            || c.now.get(),
            || c.sleeps.get() < s + 1,
            || c.sleep()
        ),
        Waited::Taken
    );
}

fn hits_matching(what: &str) -> u64 {
    crate::faked::snapshot()
        .into_iter()
        .filter(|(_, _, w, _)| w.contains(what))
        .map(|(_, _, _, n)| n)
        .sum()
}

/// Every send that may merge into a still-set event is logged with faked!.
#[test]
fn merges_are_logged_faked() {
    crate::test_util::in_own_process(concat!(module_path!(), "::merges_are_logged_faked"), || {
        let mut h = HandOver::default();
        let c = Clock::new(1);
        let start = c.now.get();
        let before = hits_matching("auto-reset event still set");
        assert_eq!(
            h.wait(start, || c.now.get(), || true, || c.sleep()),
            Waited::TimedOut
        );
        assert_eq!(
            h.wait(start, || c.now.get(), || true, || panic!("no sleep")),
            Waited::CoolingDown
        );
        assert!(hits_matching("auto-reset event still set") >= before + 2);
    });
}

#[test]
fn report_marks_each_just_before_its_send_and_hands_over_between() {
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
            "mark a", "send a", "wait", "mark b", "send b", "wait", "mark c", "send c"
        ]
    );
}

/// Wine's WOD_PushData order (waveform.c: per header, WHDR_DONE then WOM_DONE): at each WOM_DONE
/// the blocks done are exactly this one and those already notified, so a program that polls
/// WHDR_DONE during a hand-over can't rewrite a block whose WOM_DONE is still to come.
#[test]
fn at_each_wom_done_only_the_notified_blocks_are_done() {
    let done = RefCell::new(Vec::new());
    let seen = RefCell::new(Vec::new());
    let polled = RefCell::new(Vec::new());
    report(
        &[0xa, 0xb, 0xc],
        || false,
        |a| done.borrow_mut().push(a),
        |a| {
            seen.borrow_mut().push(a);
            assert_eq!(
                *done.borrow(),
                *seen.borrow(),
                "done at the WOM_DONE of {a:x}"
            );
        },
        // The hand-over: the program runs and polls its headers' WHDR_DONE.
        || polled.borrow_mut().push(done.borrow().clone()),
    );
    assert_eq!(*polled.borrow(), [vec![0xa], vec![0xa, 0xb]]);
    assert_eq!(*seen.borrow(), [0xa, 0xb, 0xc]);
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
    assert_eq!(*log.borrow(), ["mark a", "send a"]);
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

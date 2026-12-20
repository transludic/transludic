//! MsgWaitForMultipleObjects' whole-call registration on its events after the rtfix-fixes
//! review (round 1): the objects it holds, where it ends (before APCs and the timeout) and
//! nested waits while it pumps. Expected values from Wine 12 (dlls/win32u/message.c
//! NtUserMsgWaitForMultipleObjectsEx: one server select; server/thread.c, server/event.c),
//! cited per test.
//!
//! Each test runs in a process of its own (user32's state is the process's).

use super::queue_status_tests::context;
use crate::{
    HANDLE, Ptr,
    kernel32::{
        CloseHandle, CreateEventA, PulseEvent, SetEvent, WaitForSingleObject, test_register_waiter,
        test_take_grant,
    },
    test_util::{CALLBACK_A, ON_CALLBACK, in_own_process},
    user32::*,
};
use std::sync::atomic::{AtomicU32, Ordering::SeqCst};

const MWMO_ALERTABLE: u32 = 2;
const WAIT_OBJECT_0: u32 = 0;
const WAIT_TIMEOUT: u32 = 0x102;
const WAIT_IO_COMPLETION: u32 = 0xc0;
const HANDLES: u32 = 0x1_0a00;
/// Another thread waiting on the same event.
const OTHER: u32 = 21;

fn main_thread() -> runtime::Context {
    let mut ctx = context();
    ctx.thread_id = super::message::MAIN_THREAD_ID;
    ctx
}

static SET_AND_CLOSE: AtomicU32 = AtomicU32::new(0);
static PULSE: AtomicU32 = AtomicU32::new(0);

/// From the pump, as another thread would meanwhile: SetEvent, then CloseHandle of its last
/// handle.
fn set_and_close(ctx: &mut runtime::Context) {
    let h = SET_AND_CLOSE.swap(0, SeqCst);
    if h != 0 {
        assert!(SetEvent(ctx, HANDLE::from_raw(h)));
        assert!(CloseHandle(ctx, HANDLE::from_raw(h)));
    }
}

fn pulse(ctx: &mut runtime::Context) {
    let h = PULSE.swap(0, SeqCst);
    if h != 0 {
        assert!(PulseEvent(ctx, HANDLE::from_raw(h)));
    }
}

// provenance: wine-informed server/thread.c wait_on end_wait, server/event.c set_event
/// Wine: the select holds a reference on each object (wait_on grab_object, released by
/// end_wait), and SetEvent satisfied it: a CloseHandle of the last handle afterwards, before
/// the thread looks again, still leaves the wait WAIT_OBJECT_0. The thread isn't left marked as
/// released either: a pulse in its next wait releases it. It used to return WAIT_FAILED and miss
/// every later set and pulse.
#[test]
fn a_set_then_close_while_pumping_ends_the_wait() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_set_then_close_while_pumping_ends_the_wait"
        ),
        || {
            let mut ctx = main_thread();
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            ctx.memory.write::<u32>(HANDLES, ev.to_raw());
            SET_AND_CLOSE.store(ev.to_raw(), SeqCst);
            super::message::add_pump_hook(set_and_close);
            super::message::add_pump_hook(pulse);
            let r = MsgWaitForMultipleObjects(ctx, 1, Ptr::new(HANDLES), false, 500, 0);
            assert_eq!(r, WAIT_OBJECT_0);

            let next = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            ctx.memory.write::<u32>(HANDLES, next.to_raw());
            PULSE.store(next.to_raw(), SeqCst);
            let r = MsgWaitForMultipleObjects(ctx, 1, Ptr::new(HANDLES), false, 500, 0);
            assert_eq!(r, WAIT_OBJECT_0, "the next wait's pulse released it");
        },
    );
}

/// An alertable MsgWaitForMultipleObjectsEx on auto-reset `ev` (nothing signalled) whose APC
/// registers OTHER as a waiter on `ev` and then signals it with `signal`: whether OTHER was
/// released, looked at inside the APC.
fn apc_signals(signal: fn(&mut runtime::Context, HANDLE) -> bool) -> bool {
    let mut ctx = main_thread();
    let ctx = &mut ctx;
    let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
    ctx.memory.write::<u32>(HANDLES, ev.to_raw());
    let released = std::rc::Rc::new(std::cell::Cell::new(None));
    let seen = released.clone();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx: &mut runtime::Context, _, _| {
            test_register_waiter(OTHER, ev);
            assert!(signal(ctx, ev));
            seen.set(Some(test_take_grant(OTHER, ev)));
        }))
    });
    crate::kernel32::queue(ctx.thread_id, CALLBACK_A, vec![0; 5]);
    let r = MsgWaitForMultipleObjectsEx(ctx, 1, Ptr::new(HANDLES), 500, 0, MWMO_ALERTABLE);
    assert_eq!(r, WAIT_IO_COMPLETION);
    assert_eq!(
        WaitForSingleObject(ctx, ev, 0),
        WAIT_TIMEOUT,
        "nothing left set"
    );
    released.get().expect("the APC ran")
}

// provenance: wine-informed server/thread.c check_wait end_wait, server/event.c PULSE_EVENT
/// Wine: the wait ends with STATUS_USER_APC (check_wait, end_wait takes the thread off the
/// event's queue) before the APC runs, so a PulseEvent from the APC releases the thread still
/// waiting. The whole-call registration used to stay through the APC: the pulse went to the
/// finished wait and was dropped.
#[test]
fn a_pulse_from_an_apc_goes_to_a_waiting_thread() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_pulse_from_an_apc_goes_to_a_waiting_thread"
        ),
        || assert!(apc_signals(PulseEvent)),
    );
}

// provenance: wine-informed server/thread.c check_wait end_wait, server/event.c set_event
/// Wine: as for the pulse, the wait is over before the APC runs: a SetEvent of an auto-reset
/// event from the APC releases the thread still waiting at once. It used to be withheld until
/// the APC returned (an APC that then waited for that thread deadlocked).
#[test]
fn a_set_from_an_apc_goes_to_a_waiting_thread() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_set_from_an_apc_goes_to_a_waiting_thread"
        ),
        || assert!(apc_signals(SetEvent)),
    );
}

static NESTED: AtomicU32 = AtomicU32::new(0);

/// From the pump: a wait of its own on the event that times out (as a timer callback's would),
/// then a pulse of it, as another thread would make right after.
fn nested_wait_then_pulse(ctx: &mut runtime::Context) {
    let h = NESTED.swap(0, SeqCst);
    if h != 0 {
        let h = HANDLE::from_raw(h);
        assert_eq!(WaitForSingleObject(ctx, h, 10), WAIT_TIMEOUT);
        assert!(PulseEvent(ctx, h));
    }
}

// provenance: wine-informed server/thread.c wait_on end_wait (a nested select)
/// The outer wait still waits on the event after a nested wait on it (in a callback the pump
/// ran) ends: a pulse then releases it. The nested wait's end used to take the thread off the
/// event's waiters, and the pulse found nobody.
#[test]
fn a_nested_wait_leaves_the_outer_registered() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_nested_wait_leaves_the_outer_registered"
        ),
        || {
            let mut ctx = main_thread();
            let ctx = &mut ctx;
            let ev = CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
            ctx.memory.write::<u32>(HANDLES, ev.to_raw());
            NESTED.store(ev.to_raw(), SeqCst);
            super::message::add_pump_hook(nested_wait_then_pulse);
            let r = MsgWaitForMultipleObjects(ctx, 1, Ptr::new(HANDLES), false, 500, 0);
            assert_eq!(r, WAIT_OBJECT_0);
        },
    );
}

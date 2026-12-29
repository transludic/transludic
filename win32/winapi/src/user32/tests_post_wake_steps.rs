//! The steps of a post's wake (ticket 3628), each one made visible without timing: when the
//! wait's flag is set, what a wake holds locked, how often a burst wakes, what a finished wait
//! leaves behind, and MsgWait's naps under the virtual clock.

use std::{
    sync::{atomic::Ordering, mpsc},
    time::Duration,
};

use runtime::Context;

use super::message::{AFTER_LOOK, AT_WAKE, TEST_NAP_MS, WAKES, Waiting, threads_napping};
use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WM_USER: u32 = 0x0400;
const QS_KEY: u32 = 0x0001;
const QS_POSTMESSAGE: u32 = 0x0008;
const WAIT_TIMEOUT: u32 = 0x102;
const INFINITE: u32 = 0xffff_ffff;
const MSGP: u32 = 0x1_0800;
const MAIN: u32 = 1;
const WORKER: u32 = 2;
const HOUR_MS: u32 = 3_600_000;

fn main_thread() -> Context {
    let mut ctx = context_of(0x20_0000);
    assert!(host::host().main_thread.is_current());
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    crate::kernel32::lock().next_thread_id = 4;
    crate::gil::first_thread();
    ctx.thread_id = MAIN;
    ctx
}

fn post() {
    post_message(HWND::null(), WM_USER, 0, 0);
}

/// A post from a thread of the host, over before this returns.
fn post_now() {
    std::thread::spawn(post).join().unwrap();
}

fn in_process(test: &str, body: fn()) {
    in_own_process(test, || {
        // not a limit: every wait here ends at once; this only ends a run never woken.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(60));
            eprintln!("deadlocked: the wait never ended");
            std::process::exit(3);
        });
        body();
    });
}

macro_rules! own_process_test {
    ($name:ident, $body:ident) => {
        #[test]
        fn $name() {
            in_process(concat!(module_path!(), "::", stringify!($name)), $body);
        }
    };
}

/// A post between the look and the sleep: the flag was up before the look, or the sleep (an
/// hour, or the host's) never ends.
fn post_after_the_look_get() {
    let mut ctx = main_thread();
    TEST_NAP_MS.store(HOUR_MS, Ordering::Relaxed);
    *AFTER_LOOK.lock().unwrap() = Some(post_now);
    assert_eq!(GetMessageA(&mut ctx, Ptr::new(MSGP), HWND::null(), 0, 0), 1);
}

fn post_after_the_look_get_napping() {
    let mut ctx = main_thread();
    TEST_NAP_MS.store(HOUR_MS, Ordering::Relaxed);
    assert_ne!(
        SetTimer(&mut ctx, HWND::null(), crate::Uptr(0), HOUR_MS, Ptr::new(0)).low(),
        0
    );
    *AFTER_LOOK.lock().unwrap() = Some(post_now);
    assert_eq!(GetMessageA(&mut ctx, Ptr::new(MSGP), HWND::null(), 0, 0), 1);
}

fn post_after_the_look_msg_wait() {
    let mut ctx = main_thread();
    TEST_NAP_MS.store(HOUR_MS, Ordering::Relaxed);
    *AFTER_LOOK.lock().unwrap() = Some(post_now);
    let r = MsgWaitForMultipleObjects(&mut ctx, 0, Ptr::new(0), false, INFINITE, QS_POSTMESSAGE);
    assert_eq!(r, 0);
}

/// Another thread takes both queues' locks while the wake waits for it: held by the poster,
/// they would never come free.
fn locks_are_free() {
    let (done, free) = mpsc::channel();
    std::thread::spawn(move || {
        super::message::lock_queues();
        done.send(()).unwrap();
    });
    // not a limit: taking two free locks; this only fails a wake made with one held.
    free.recv_timeout(Duration::from_secs(20))
        .expect("a lock is held while waking");
}

fn no_lock_held_while_waking() {
    let mut ctx = main_thread();
    *AT_WAKE.lock().unwrap() = Some(locks_are_free);
    let waiting = Waiting::in_host();
    post();
    drop(waiting);
    let waiting = Waiting::napping(MAIN);
    post();
    drop(waiting);
    let waiting = Waiting::napping(WORKER);
    assert!(PostThreadMessageA(
        &mut context_of(0x1000),
        WORKER,
        WM_USER,
        0,
        0
    ));
    drop(waiting);
    assert_eq!(WAKES.load(Ordering::SeqCst), 3);
}

fn a_burst_wakes_once() {
    let _ctx = main_thread();
    let waiting = Waiting::in_host();
    for _ in 0..100 {
        post();
    }
    assert_eq!(WAKES.load(Ordering::SeqCst), 1);
    drop(waiting);
    let waiting = Waiting::napping(MAIN);
    for _ in 0..100 {
        post();
    }
    assert_eq!(WAKES.load(Ordering::SeqCst), 2);
    drop(waiting);
}

fn a_finished_wait_is_not_woken() {
    let mut ctx = main_thread();
    drop(Waiting::in_host());
    post();
    drop(Waiting::napping(MAIN));
    post();
    drop(Waiting::napping(WORKER));
    assert_eq!(threads_napping(), 0);
    assert!(PostThreadMessageA(
        &mut context_of(0x1000),
        WORKER,
        WM_USER,
        0,
        0
    ));
    assert_eq!(WAKES.load(Ordering::SeqCst), 0);
}

/// A thread that ends inside its wait (ExitThread in a callback, TerminateThread) never drops
/// it: the thread's end (user32::thread_exited, which both run) takes it back.
fn an_ended_threads_wait_is_taken_back() {
    let _ctx = main_thread();
    let other = Waiting::napping(3);
    std::mem::forget(Waiting::napping(WORKER));
    // (A wait inside a wait.)
    std::mem::forget(Waiting::napping(WORKER));
    assert_eq!(threads_napping(), 3);
    crate::user32::thread_exited(WORKER);
    assert_eq!(threads_napping(), 1);
    // A drop after the end (an unwinding thread's) takes nothing of another's.
    let late = Waiting::napping(WORKER);
    crate::user32::thread_exited(WORKER);
    drop(late);
    assert_eq!(threads_napping(), 1);
    drop(other);
    assert_eq!(threads_napping(), 0);
}

/// Under the virtual clock, with another thread and no deterministic turns, a timed MsgWait
/// still times out: its naps move the clock.
fn msg_wait_times_out_under_the_virtual_clock() {
    // SAFETY: in its own process, before any thread reads the environment.
    unsafe { envvar::set_var("THESEUS_VCLOCK", "1") };
    let mut ctx = main_thread();
    assert!(host::vclock::on());
    let ticket = crate::gil::thread_created();
    let (end, ended) = mpsc::channel::<()>();
    let t = std::thread::spawn(move || {
        crate::gil::thread_body(ticket, || {
            crate::gil::blocking(|| {
                let _ = ended.recv();
            });
        })
    });
    let r = MsgWaitForMultipleObjects(&mut ctx, 0, Ptr::new(0), false, 50, QS_KEY);
    assert_eq!(r, WAIT_TIMEOUT);
    drop(end);
    crate::gil::blocking(|| t.join().unwrap());
}

own_process_test!(after_the_look_get, post_after_the_look_get);
own_process_test!(after_the_look_get_napping, post_after_the_look_get_napping);
own_process_test!(after_the_look_msg_wait, post_after_the_look_msg_wait);
own_process_test!(no_lock_held, no_lock_held_while_waking);
own_process_test!(burst, a_burst_wakes_once);
own_process_test!(finished_wait, a_finished_wait_is_not_woken);
own_process_test!(ended_thread, an_ended_threads_wait_is_taken_back);
own_process_test!(virtual_clock, msg_wait_times_out_under_the_virtual_clock);

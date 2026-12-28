//! What a post or a quit does to a wait for messages (ticket 3628), beside tests_post_wake.rs:
//! the waits it must end there and doesn't try, and one it must not end. As there, the naps
//! between looks for input last longer than the test (message::TEST_NAP_MS), so that a nap only
//! ends by being woken.

use std::{sync::atomic::Ordering, thread::JoinHandle, time::Duration};

use runtime::Context;

use crate::{
    Ptr,
    test_util::{context_of, in_own_process, thread_cpu_time},
    user32::*,
};

const WM_USER: u32 = 0x0400;
const WM_QUIT: u32 = 0x0012;
const QS_KEY: u32 = 0x0001;
const QS_POSTMESSAGE: u32 = 0x0008;
const PM_REMOVE: u32 = 1;
const WAIT_TIMEOUT: u32 = 0x102;
const INFINITE: u32 = 0xffff_ffff;
const MSGP: u32 = 0x1_0800;
const HANDLES: u32 = 0x1_0900;
const MAIN: u32 = 1;
const WORKER: u32 = 2;

/// The test's thread as the program's main thread, and SDL's (headless).
fn main_thread() -> Context {
    let mut ctx = context_of(0x20_0000);
    assert!(host::host().main_thread.is_current());
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    crate::kernel32::lock().next_thread_id = 4;
    crate::gil::first_thread();
    super::message::TEST_NAP_MS.store(3_600_000, Ordering::Relaxed);
    ctx.thread_id = MAIN;
    ctx
}

/// A thread of the host that posts WM_USER(5) to the main thread after `ms`.
fn post_after(ms: u64) -> JoinHandle<()> {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(ms));
        post_message(HWND::null(), WM_USER, 5, 0);
    })
}

/// (message, wParam) at MSGP.
fn message(ctx: &Context) -> (u32, u32) {
    let m: [u32; 3] = ctx.memory.read(MSGP);
    (m[1], m[2])
}

/// PostQuitMessage in a window procedure another program thread runs quits the main thread's
/// loop, whose windows they are here: its GetMessage returns 0 then, with the exit code.
fn a_quit_from_another_thread_ends_get_message() {
    let mut ctx = main_thread();
    let ticket = crate::gil::thread_created();
    let t = std::thread::spawn(move || {
        crate::gil::thread_body(ticket, || {
            let mut ctx = context_of(0x20_0000);
            ctx.thread_id = WORKER;
            // (So that the main thread sleeps; were it still awake, it would see the quit.)
            crate::gil::blocking(|| std::thread::sleep(Duration::from_millis(300)));
            super::message::in_window_proc(|| PostQuitMessage(&mut ctx, 7));
        })
    });
    assert_eq!(GetMessageA(&mut ctx, Ptr::new(MSGP), HWND::null(), 0, 0), 0);
    assert_eq!(message(&ctx), (WM_QUIT, 7));
    crate::gil::blocking(|| t.join().expect("the worker failed"));
}

/// fWaitAll: the wait is over once the handles are signalled and there is input, here a post
/// that comes while it sleeps.
fn a_post_ends_a_wait_for_all() {
    let mut ctx = main_thread();
    let event = crate::kernel32::CreateEventA(&mut ctx, Ptr::new(0), true, true, Ptr::new(0));
    ctx.memory.write::<u32>(HANDLES, event.to_raw());
    let poster = post_after(300);
    let r = MsgWaitForMultipleObjects(
        &mut ctx,
        1,
        Ptr::new(HANDLES),
        true,
        INFINITE,
        QS_POSTMESSAGE,
    );
    assert_eq!(r, 0);
    assert!(PeekMessageA(
        &mut ctx,
        Ptr::new(MSGP),
        HWND::null(),
        0,
        0,
        PM_REMOVE
    ));
    assert_eq!(message(&ctx), (WM_USER, 5));
    poster.join().unwrap();
}

/// A post isn't input a wait for QS_KEY asked for: the wait goes on for its whole time, asleep.
fn a_post_outside_the_mask_ends_nothing() {
    let mut ctx = main_thread();
    let poster = post_after(100);
    let (start, cpu) = (std::time::Instant::now(), thread_cpu_time());
    let r = MsgWaitForMultipleObjects(&mut ctx, 0, Ptr::new(HANDLES), false, 1000, QS_KEY);
    let (waited, cpu) = (start.elapsed(), thread_cpu_time() - cpu);
    assert_eq!(r, WAIT_TIMEOUT);
    // (Both clocks are cut to milliseconds: a little less than 1000 is right.)
    assert!(
        waited >= Duration::from_millis(980),
        "ended after {waited:?}"
    );
    // Asleep: a wait that went round without sleeping would use most of the second.
    assert!(cpu < Duration::from_millis(300), "{cpu:?} of CPU time");
    poster.join().unwrap();
}

/// `body` in a process of its own, with guest threads taking `mode` ("turn" or "parallel").
fn run(test: &str, mode: &str, body: fn()) {
    in_own_process(test, || {
        // SAFETY: in its own process, before any thread reads the environment.
        unsafe { envvar::set_var("THESEUS_THREADS", mode) };
        assert_eq!(crate::gil::parallel(), mode == "parallel");
        // not a limit: every wait here is over within a second or so; this only ends a run
        // whose wait was never woken.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(60));
            eprintln!("deadlocked: the wait never ended");
            std::process::exit(3);
        });
        body();
    });
}

macro_rules! in_both_modes {
    ($name:ident, $body:expr) => {
        mod $name {
            use super::*;

            #[test]
            fn turn() {
                run(concat!(module_path!(), "::turn"), "turn", $body);
            }

            // (Another processor takes turns unless the build has software TSO: gil.rs.)
            #[cfg(target_arch = "x86_64")]
            #[test]
            fn parallel() {
                run(concat!(module_path!(), "::parallel"), "parallel", $body);
            }
        }
    };
}

in_both_modes!(quit, a_quit_from_another_thread_ends_get_message);
in_both_modes!(wait_all, a_post_ends_a_wait_for_all);
in_both_modes!(outside_the_mask, a_post_outside_the_mask_ends_nothing);

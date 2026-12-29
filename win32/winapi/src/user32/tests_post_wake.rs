//! A message posted by a thread of the host (a plain std::thread: not a program thread, no
//! Context, no turn) ends a program thread's wait for messages (ticket 3628): GetMessage
//! blocks until a message is posted to the queue, and MsgWaitForMultipleObjects until input of
//! its mask arrives (Windows' documented behaviour of both).
//!
//! The naps between looks for input are made longer than the test (message::TEST_NAP_MS), so
//! that a nap only ends by being woken: with the usual 10 ms, a post that wakes nothing would
//! just arrive late.

use std::{
    sync::{atomic::Ordering, mpsc},
    thread::JoinHandle,
    time::Duration,
};

use runtime::Context;

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WM_USER: u32 = 0x0400;
const QS_POSTMESSAGE: u32 = 0x0008;
const PM_REMOVE: u32 = 1;
const INFINITE: u32 = 0xffff_ffff;
const MSGP: u32 = 0x1_0800;
const HANDLES: u32 = 0x1_0900;
const MAIN: u32 = 1;
const WORKER: u32 = 2;
const WINDOW: u32 = 0x20010;
const HOUR_MS: u32 = 3_600_000;

/// The calls under test as a 32-bit or a 64-bit program makes them.
#[derive(Clone, Copy)]
struct Calls {
    /// GetMessageA(MSGP, null, 0, 0).
    get: fn(&mut Context) -> u32,
    /// MsgWaitForMultipleObjects(count, HANDLES, FALSE, INFINITE, QS_POSTMESSAGE).
    wait: fn(&mut Context, u32) -> u32,
    /// A 64-bit program's: its MSG has the message at +8, not +4 as `message` reads it, and
    /// GetMessage's 64-bit layout is another ticket, so the fields aren't checked.
    wide: bool,
}

const X86: Calls = Calls {
    wide: false,
    get: |ctx| GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0) as u32,
    wait: |ctx, count| {
        MsgWaitForMultipleObjects(
            ctx,
            count,
            Ptr::new(HANDLES),
            false,
            INFINITE,
            QS_POSTMESSAGE,
        )
    },
};

#[cfg(feature = "x64")]
const X64: Calls = Calls {
    wide: true,
    get: |ctx| {
        let args = [MSGP.into(), 0, 0, 0];
        crate::test_util::call_win64(ctx, GetMessageA_win64, &args) as u32
    },
    wait: |ctx, count| {
        let args = [
            count.into(),
            HANDLES.into(),
            0,
            INFINITE.into(),
            QS_POSTMESSAGE.into(),
        ];
        crate::test_util::call_win64(ctx, MsgWaitForMultipleObjects_win64, &args) as u32
    },
};

/// The message at MSGP: (hwnd, message, wParam).
fn message(ctx: &Context) -> (u32, u32, u32) {
    let m: [u32; 7] = ctx.memory.read(MSGP);
    (m[0], m[1], m[2])
}

/// The test's thread as the program's main thread, and SDL's (headless: SDL's events alone).
fn main_thread() -> Context {
    let mut ctx = context_of(0x20_0000);
    // The host's first user: its wait() is SDL's on this thread only.
    assert!(host::host().main_thread.is_current());
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    crate::kernel32::lock().next_thread_id = 4;
    crate::gil::first_thread();
    super::message::TEST_NAP_MS.store(HOUR_MS, Ordering::Relaxed);
    ctx.thread_id = MAIN;
    ctx
}

/// A thread of the host that posts WM_USER(wparam) to `hwnd` (0: the main thread) once the
/// reader has had time to fall asleep. (Were it not asleep yet, it would see the message
/// without a wake: no failure.)
fn post_later(hwnd: u32, wparam: u32) -> JoinHandle<()> {
    std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(300));
        post_message(HWND::from_raw(hwnd), WM_USER, wparam, 0);
    })
}

/// A second program thread that does nothing until the sender is dropped, the turn handed over.
fn idle_thread() -> (mpsc::Sender<()>, JoinHandle<()>) {
    let ticket = crate::gil::thread_created();
    let (end, ended) = mpsc::channel::<()>();
    let t = std::thread::spawn(move || {
        crate::gil::thread_body(ticket, || {
            crate::gil::blocking(|| {
                let _ = ended.recv();
            });
        })
    });
    (end, t)
}

fn finish((end, t): (mpsc::Sender<()>, JoinHandle<()>)) {
    drop(end);
    crate::gil::blocking(|| t.join().unwrap());
}

/// Run `body` as program thread WORKER, which owns the window WINDOW; the main thread waits
/// for it.
fn in_worker(body: impl FnOnce(&mut Context) + Send + 'static) {
    let info = WndInfo {
        class: 0xc000,
        wndproc: 0x1234,
        unicode: false,
        style: 0x00cf_0000,
        ex_style: 0,
        parent: 0,
        owner: 0,
        id: 0,
        hinstance: 0,
        userdata: 0,
        extra: vec![],
        rect: crate::RECT::default(),
        visible: false,
        style_hidden: false,
        tid: WORKER,
    };
    lock().windows.windows.insert(WINDOW, info);
    let ticket = crate::gil::thread_created();
    let t = std::thread::spawn(move || {
        crate::gil::thread_body(ticket, || {
            let mut ctx = context_of(0x20_0000);
            ctx.thread_id = WORKER;
            body(&mut ctx);
        })
    });
    crate::gil::blocking(|| t.join().expect("the worker failed"));
}

fn get_one(calls: Calls, ctx: &mut Context, hwnd: u32) {
    let poster = post_later(hwnd, 5);
    assert_eq!((calls.get)(ctx), 1);
    if !calls.wide {
        assert_eq!(message(ctx), (hwnd, WM_USER, 5));
    }
    poster.join().unwrap();
}

/// MsgWait with no handle, then with an event nobody sets: it returns for the queue, and the
/// message is there.
fn wait_both(calls: Calls, ctx: &mut Context, hwnd: u32) {
    let event = crate::kernel32::CreateEventA(ctx, Ptr::new(0), false, false, Ptr::new(0));
    ctx.memory.write::<u32>(HANDLES, event.to_raw());
    for count in [0, 1] {
        let poster = post_later(hwnd, count);
        // WAIT_OBJECT_0 + count: the queue.
        assert_eq!((calls.wait)(ctx, count), count);
        assert!(PeekMessageA(
            ctx,
            Ptr::new(MSGP),
            HWND::null(),
            0,
            0,
            PM_REMOVE
        ));
        if !calls.wide {
            assert_eq!(message(ctx), (hwnd, WM_USER, count));
        }
        poster.join().unwrap();
    }
}

fn get_alone(calls: Calls) {
    let mut ctx = main_thread();
    // Twice: the second wait is woken as the first was.
    get_one(calls, &mut ctx, 0);
    get_one(calls, &mut ctx, 0);
}

fn get_with_a_second_thread(calls: Calls) {
    let mut ctx = main_thread();
    let other = idle_thread();
    get_one(calls, &mut ctx, 0);
    finish(other);
}

fn get_with_a_timer(calls: Calls) {
    let mut ctx = main_thread();
    assert_ne!(
        SetTimer(&mut ctx, HWND::null(), crate::Uptr(0), HOUR_MS, Ptr::new(0)).low(),
        0
    );
    get_one(calls, &mut ctx, 0);
}

/// GetMessage with a message range, which waits in a loop of its own.
fn get_filtered() {
    let mut ctx = main_thread();
    let poster = post_later(0, 6);
    assert_eq!(
        GetMessageA(&mut ctx, Ptr::new(MSGP), HWND::null(), WM_USER, WM_USER),
        1
    );
    assert_eq!(message(&ctx), (0, WM_USER, 6));
    poster.join().unwrap();
}

fn msg_wait_main(calls: Calls) {
    let mut ctx = main_thread();
    wait_both(calls, &mut ctx, 0);
}

fn get_in_a_worker(calls: Calls) {
    let _main = main_thread();
    in_worker(move |ctx| get_one(calls, ctx, WINDOW));
}

fn msg_wait_in_a_worker(calls: Calls) {
    let _main = main_thread();
    in_worker(move |ctx| wait_both(calls, ctx, WINDOW));
}

const EACH: u32 = 500;

/// Two threads of the host posting EACH messages each (WM_USER + 1 and + 2, counted in
/// wParam), pausing now and then so that the reader falls asleep again and again.
fn two_posters() -> [JoinHandle<()>; 2] {
    [1, 2].map(|who| {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(200));
            for n in 0..EACH {
                post_message(HWND::null(), WM_USER + who, n, 0);
                if n % 16 == who {
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        })
    })
}

/// The message at MSGP is its poster's next one.
fn in_order(ctx: &Context, next: &mut [u32; 2]) {
    let (_, msg, n) = message(ctx);
    let who = usize::from(msg == WM_USER + 2);
    assert!(msg == WM_USER + 1 || msg == WM_USER + 2, "{msg:#x}");
    assert_eq!(n, next[who], "from poster {who}");
    next[who] += 1;
}

fn read_all_by_get_message(ctx: &mut Context) {
    let posters = two_posters();
    let mut next = [0; 2];
    for _ in 0..2 * EACH {
        assert_eq!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0), 1);
        in_order(ctx, &mut next);
    }
    assert_eq!(next, [EACH; 2]);
    posters.map(|t| t.join().unwrap());
}

fn thousand_posts() {
    let mut ctx = main_thread();
    read_all_by_get_message(&mut ctx);
}

fn thousand_posts_with_a_second_thread() {
    let mut ctx = main_thread();
    let other = idle_thread();
    read_all_by_get_message(&mut ctx);
    finish(other);
}

fn thousand_posts_by_msg_wait() {
    let mut ctx = main_thread();
    let posters = two_posters();
    let mut next = [0; 2];
    while next != [EACH; 2] {
        while PeekMessageA(&mut ctx, Ptr::new(MSGP), HWND::null(), 0, 0, PM_REMOVE) {
            in_order(&ctx, &mut next);
        }
        if next != [EACH; 2] {
            assert_eq!((X86.wait)(&mut ctx, 0), 0);
        }
    }
    posters.map(|t| t.join().unwrap());
}

/// `body` in a process of its own, with guest threads taking `mode` ("turn" or "parallel").
fn run(test: &str, mode: &str, body: impl FnOnce()) {
    in_own_process(test, || {
        // SAFETY: in its own process, before any thread reads the environment.
        unsafe { envvar::set_var("THESEUS_THREADS", mode) };
        assert_eq!(crate::gil::parallel(), mode == "parallel");
        // not a limit: every message here arrives within a second or so (the posters' own
        // pauses); this only ends a run whose wait was never woken.
        std::thread::spawn(|| {
            std::thread::sleep(Duration::from_secs(60));
            eprintln!("deadlocked: a posted message never ended the wait");
            std::process::exit(3);
        });
        body();
    });
}

macro_rules! in_both_modes {
    ($name:ident, $body:expr) => {
        mod $name {
            #[allow(unused_imports)]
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

in_both_modes!(main_alone, || get_alone(X86));
in_both_modes!(main_second_thread, || get_with_a_second_thread(X86));
in_both_modes!(main_timer, || get_with_a_timer(X86));
in_both_modes!(main_filtered, get_filtered);
in_both_modes!(main_msg_wait, || msg_wait_main(X86));
in_both_modes!(worker_get, || get_in_a_worker(X86));
in_both_modes!(worker_msg_wait, || msg_wait_in_a_worker(X86));
in_both_modes!(thousand, thousand_posts);
in_both_modes!(thousand_napping, thousand_posts_with_a_second_thread);
in_both_modes!(thousand_msg_wait, thousand_posts_by_msg_wait);
#[cfg(feature = "x64")]
in_both_modes!(x64_main_alone, || get_alone(X64));
#[cfg(feature = "x64")]
in_both_modes!(x64_main_second_thread, || get_with_a_second_thread(X64));
#[cfg(feature = "x64")]
in_both_modes!(x64_main_timer, || get_with_a_timer(X64));
#[cfg(feature = "x64")]
in_both_modes!(x64_main_msg_wait, || msg_wait_main(X64));
#[cfg(feature = "x64")]
in_both_modes!(x64_worker_get, || get_in_a_worker(X64));
#[cfg(feature = "x64")]
in_both_modes!(x64_worker_msg_wait, || msg_wait_in_a_worker(X64));

//! WaitMessage waits as Wine's NtUserWaitMessage: NtUserMsgWaitForMultipleObjectsEx(0, NULL,
//! INFINITE, QS_ALLINPUT, 0) (dlls/win32u/message.c). It ends for a SetTimer timer that comes
//! due and for a message another thread posts, and lets that thread run meanwhile (issue 1798:
//! it blocked in the host's event wait, holding the turn, so neither ever came).

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::queue_status_tests::{context, peek, window},
    user32::*,
};

const WM_USER: u32 = 0x0400;
const WM_TIMER: u32 = 0x0113;
const PM_REMOVE: u32 = 1;
const MAIN: u32 = 1;

/// Ends the test process if WaitMessage never returns.
fn watchdog(secs: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(secs));
        eprintln!("deadlocked: WaitMessage never returned");
        std::process::exit(3);
    });
}

// provenance: wine-informed dlls/win32u/message.c NtUserWaitMessage
#[test]
fn wait_message_ends_for_a_timer() {
    in_own_process(
        concat!(module_path!(), "::wait_message_ends_for_a_timer"),
        || {
            watchdog(20);
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            assert_ne!(
                SetTimer(ctx, hwnd, crate::Uptr(7), 20, Ptr::new(0)).low(),
                0
            );
            assert!(WaitMessage(ctx));
            assert_eq!(peek(ctx, PM_REMOVE), Some(WM_TIMER));
            assert!(KillTimer(ctx, hwnd, crate::Uptr(7)));
        },
    );
}

// provenance: wine-informed dlls/win32u/message.c NtUserWaitMessage
#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn wait_message_ends_for_another_threads_post() {
    in_own_process(
        concat!(
            module_path!(),
            "::wait_message_ends_for_another_threads_post"
        ),
        || {
            watchdog(20);
            let mut ctx = context();
            let ctx = &mut ctx;
            ctx.thread_id = MAIN;
            crate::kernel32::lock().next_thread_id = 3;
            crate::gil::first_thread();
            let ticket = crate::gil::thread_created();
            let t = std::thread::spawn(move || {
                crate::gil::thread_body(ticket, || {
                    let mut worker = context_of(0x20_0000);
                    worker.thread_id = 2;
                    assert!(PostThreadMessageA(&mut worker, MAIN, WM_USER, 5, 0));
                })
            });
            assert!(WaitMessage(ctx));
            assert_eq!(peek(ctx, PM_REMOVE), Some(WM_USER));
            crate::gil::blocking(|| t.join().unwrap());
        },
    );
}

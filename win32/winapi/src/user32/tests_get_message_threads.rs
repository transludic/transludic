//! GetMessage on the main thread with an empty queue waits for a message another thread posts
//! (issue 1422: Wine's clipboard.c test_messages hung in its GetMessageA loop after
//! clipboard.c:1405: the main thread blocked in the host's event wait holding the turn, so the
//! clipboard thread it had just created never ran). Wine: dlls/win32u/message.c
//! NtUserGetMessage waits (wait_message_reply/wait_objects) for any message to the thread's
//! queue, a posted one from another thread included.

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WM_USER: u32 = 0x0400;
const MSGP: u32 = 0x1_0800;
const MAIN: u32 = 1;

/// Ends the test process if it deadlocks (the main thread never gets the message).
fn watchdog(secs: u64) {
    std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_secs(secs));
        eprintln!("deadlocked: GetMessage never returned");
        std::process::exit(3);
    });
}

#[cfg(all(target_os = "linux", target_arch = "x86_64"))]
#[test]
fn main_get_message_gets_another_threads_post() {
    in_own_process(
        concat!(
            module_path!(),
            "::main_get_message_gets_another_threads_post"
        ),
        || {
            watchdog(20);
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            crate::kernel32::lock().next_thread_id = 3;
            let ctx = &mut ctx;
            ctx.thread_id = MAIN;
            crate::gil::first_thread();
            let ticket = crate::gil::thread_created();
            let t = std::thread::spawn(move || {
                crate::gil::thread_body(ticket, || {
                    let mut worker = context_of(0x20_0000);
                    worker.thread_id = 2;
                    assert!(PostThreadMessageA(&mut worker, MAIN, WM_USER, 5, 0));
                })
            });
            assert!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0) > 0);
            let m: [u32; 7] = ctx.memory.read(MSGP);
            assert_eq!(m[1..3], [WM_USER, 5]);
            crate::gil::blocking(|| t.join().unwrap());
        },
    );
}

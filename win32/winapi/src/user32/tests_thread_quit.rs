//! PostQuitMessage is the calling thread's (issue 1024). Microsoft: "PostQuitMessage posts a
//! WM_QUIT message to the thread's message queue"; Wine: server/queue.c post_quit_message sets
//! the calling thread's queue's quit flag, and get_message hands it out only once no posted
//! message is waiting, whatever the message range (get_quit_message doesn't check it).

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WM_QUIT: u32 = 0x0012;
const WM_USER: u32 = 0x0400;
const PM_NOREMOVE: u32 = 0;
const PM_REMOVE: u32 = 1;
const MSGP: u32 = 0x1_0800;
const MAIN: u32 = 1;
const WORKER: u32 = 7;

fn read_msg(ctx: &runtime::Context) -> [u32; 3] {
    let m: [u32; 7] = ctx.memory.read(MSGP);
    [m[0], m[1], m[2]]
}

fn peek(ctx: &mut runtime::Context, min: u32, max: u32, flags: u32) -> bool {
    PeekMessageA(ctx, Ptr::new(MSGP), HWND::null(), min, max, flags)
}

#[test]
fn worker_post_quit_message_is_the_workers() {
    in_own_process(
        concat!(module_path!(), "::worker_post_quit_message_is_the_workers"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            // (Threads 2..=WORKER exist, as if CreateThread had made them: PostThreadMessage
            // refuses an id that isn't a thread.)
            crate::kernel32::lock().next_thread_id = WORKER + 1;

            ctx.thread_id = WORKER;
            PostQuitMessage(ctx, 3);

            // The main thread's queue has no WM_QUIT.
            ctx.thread_id = MAIN;
            for _ in 0..100 {
                if !peek(ctx, 0, 0, PM_REMOVE) {
                    break;
                }
                assert_ne!(
                    read_msg(ctx)[1],
                    WM_QUIT,
                    "the worker's quit reached the main thread"
                );
            }

            // The worker's: after its posted messages, whatever the range, once.
            ctx.thread_id = WORKER;
            assert!(PostThreadMessageA(ctx, WORKER, WM_USER, 1, 0));
            assert!(peek(ctx, WM_USER + 1, WM_USER + 2, PM_NOREMOVE));
            assert_eq!(read_msg(ctx)[1..], [WM_QUIT, 3]);
            assert!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0) > 0);
            assert_eq!(read_msg(ctx)[1..], [WM_USER, 1]);
            assert_eq!(GetMessageA(ctx, Ptr::new(MSGP), HWND::null(), 0, 0), 0);
            assert_eq!(read_msg(ctx)[1..], [WM_QUIT, 3]);
            assert!(!peek(ctx, 0, 0, PM_REMOVE), "WM_QUIT twice");
        },
    );
}

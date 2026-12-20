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

/// A window procedure a worker's SendMessage runs is the window's thread's code: the window is
/// the main thread's (GetWindowThreadProcessId), and the procedure runs on that thread, as on
/// Windows. Its PostQuitMessage (a WM_DESTROY handler's, from a worker's DestroyWindow
/// or SendMessage(WM_CLOSE)) quits the main thread's loop, not the worker's.
#[test]
fn window_procedure_quit_is_the_windows_thread() {
    use super::tests_sendmessage::{join, spawn, watchdog};
    use crate::test_util::{CALLBACK_4, ON_CALLBACK};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };
    const WM_NCCREATE: u32 = 0x0081;
    in_own_process(
        concat!(
            module_path!(),
            "::window_procedure_quit_is_the_windows_thread"
        ),
        || {
            watchdog(120);
            crate::gil::first_thread();
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            // (Threads 2..=WORKER exist, as if CreateThread had made them.)
            crate::kernel32::lock().next_thread_id = WORKER + 1;
            let ctx = &mut ctx;
            ctx.thread_id = MAIN;
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut runtime::Context, _addr, a| {
                    if a[1] == WM_USER {
                        PostQuitMessage(ctx, 9);
                    }
                    ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
                }))
            });
            let name = 0x1_0400;
            crate::guest::write_bytes(&mut ctx.memory, name, b"quitter\0");
            let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, name, 0];
            ctx.memory.write(0x1_0900, wcx);
            assert_ne!(RegisterClassExA(ctx, 0x1_0900), 0);
            let hwnd = CreateWindowExA(
                ctx,
                0,
                Ptr::new(name),
                Ptr::new(0),
                0x8000_0000, // WS_POPUP
                0,
                0,
                crate::FromABIParam::from_abi(8),
                crate::FromABIParam::from_abi(8),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!hwnd.is_null());

            // The worker, a real thread: its SendMessage runs the procedure here, on the
            // window's thread, while this thread pumps (issue 2213).
            let raw = hwnd.to_raw();
            let worker_quit = Arc::new(AtomicBool::new(true));
            let done = Arc::new(AtomicBool::new(false));
            let wq = worker_quit.clone();
            let t = spawn(WORKER, &done, move |ctx| {
                SendMessageA(ctx, HWND::from_raw(raw), WM_USER, 0, 0);
                wq.store(peek(ctx, 0, 0, PM_REMOVE), Ordering::SeqCst);
            });
            // (This loop takes the WM_QUIT the procedure posts while it serves the send.)
            let mut quit = false;
            for _ in 0..4000 {
                while peek(ctx, 0, 0, PM_REMOVE) {
                    quit |= read_msg(ctx)[1..] == [WM_QUIT, 9];
                }
                if done.load(Ordering::SeqCst) {
                    break;
                }
                crate::kernel32::Sleep(ctx, 5);
            }
            join(t);
            assert!(
                !worker_quit.load(Ordering::SeqCst),
                "the quit went to the worker"
            );
            for _ in 0..100 {
                if !peek(ctx, 0, 0, PM_REMOVE) {
                    break;
                }
                quit |= read_msg(ctx)[1..] == [WM_QUIT, 9];
            }
            assert!(quit, "the main thread's loop didn't get WM_QUIT");
        },
    );
}

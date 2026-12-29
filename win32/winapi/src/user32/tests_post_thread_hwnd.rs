//! Cross-thread PostMessage routing by target window's owning thread (A2-01) and
//! imm32!ImmDisableIME (A2-20).

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WM_QUIT: u32 = 0x0012;
const WM_USER: u32 = 0x0400;
const PM_REMOVE: u32 = 1;
const MSGP: u32 = 0x1_0800;
const MAIN: u32 = 1;
const WORKER: u32 = 7;

fn make_window(hwnd: u32, tid: u32, style: u32) {
    let info = WndInfo {
        class: 0xc000,
        wndproc: 0x1234,
        unicode: false,
        style,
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
        tid,
    };
    lock().windows.windows.insert(hwnd, info);
}

#[test]
fn post_message_routes_to_owning_thread_and_wakes_getmessage() {
    use super::tests_sendmessage::{join, spawn, watchdog};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, AtomicI32, Ordering},
    };
    in_own_process(
        concat!(
            module_path!(),
            "::post_message_routes_to_owning_thread_and_wakes_getmessage"
        ),
        || {
            watchdog(30);
            crate::gil::first_thread();
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            crate::kernel32::lock().next_thread_id = WORKER + 1;
            let ctx = &mut ctx;
            ctx.thread_id = MAIN;

            let worker_hwnd = 0x20010;
            let main_hwnd = 0x20020;
            make_window(worker_hwnd, WORKER, 0x00cf_0000);
            make_window(main_hwnd, MAIN, 0x00cf_0000);

            // Spawn worker blocked in GetMessage waiting for WM_USER then WM_QUIT.
            let done = Arc::new(AtomicBool::new(false));
            let got_user = Arc::new(AtomicBool::new(false));
            let quit_ret = Arc::new(AtomicI32::new(-99));
            let gu = got_user.clone();
            let qr = quit_ret.clone();
            let t = spawn(WORKER, &done, move |wctx| {
                let r1 = GetMessageA(wctx, Ptr::new(MSGP), HWND::null(), 0, 0);
                let m1: [u32; 7] = wctx.memory.read(MSGP);
                if r1 == 1 && m1[0] == worker_hwnd && m1[1] == WM_USER && m1[2] == 0x42 {
                    gu.store(true, Ordering::SeqCst);
                }
                let r2 = GetMessageA(wctx, Ptr::new(MSGP), HWND::null(), 0, 0);
                qr.store(r2, Ordering::SeqCst);
            });

            crate::kernel32::Sleep(ctx, 10);
            // Main thread posts WM_USER and WM_QUIT directly to the worker's HWND.
            assert!(PostMessageA(
                ctx,
                HWND::from_raw(worker_hwnd),
                WM_USER,
                0x42,
                0x99
            ));
            assert!(PostMessageA(
                ctx,
                HWND::from_raw(worker_hwnd),
                WM_QUIT,
                5,
                0
            ));
            join(t);

            assert!(got_user.load(Ordering::SeqCst), "worker missed WM_USER");
            assert_eq!(
                quit_ret.load(Ordering::SeqCst),
                0,
                "GetMessage must return 0 for posted WM_QUIT"
            );

            // Main thread queue must not have received the worker's messages.
            assert!(!PeekMessageA(
                ctx,
                Ptr::new(MSGP),
                HWND::null(),
                0,
                0,
                PM_REMOVE
            ));

            // HWND_BROADCAST routes to both main and worker top-level windows (a registered
            // message: one from WM_USER to 0xBFFF isn't broadcast, issue 3508).
            const REGISTERED: u32 = 0xc007;
            assert!(PostMessageA(
                ctx,
                HWND::from_raw(0xffff),
                REGISTERED,
                0x11,
                0x22
            ));
            assert!(PeekMessageA(
                ctx,
                Ptr::new(MSGP),
                HWND::null(),
                0,
                0,
                PM_REMOVE
            ));
            let mm: [u32; 7] = ctx.memory.read(MSGP);
            assert_eq!((mm[0], mm[1], mm[2]), (main_hwnd, REGISTERED, 0x11));

            ctx.thread_id = WORKER;
            assert!(PeekMessageA(
                ctx,
                Ptr::new(MSGP),
                HWND::null(),
                0,
                0,
                PM_REMOVE
            ));
            let wm: [u32; 7] = ctx.memory.read(MSGP);
            assert_eq!((wm[0], wm[1], wm[2]), (worker_hwnd, REGISTERED, 0x11));
        },
    );
}

#[test]
fn imm_disable_ime_validates_thread_id() {
    in_own_process(
        concat!(module_path!(), "::imm_disable_ime_validates_thread_id"),
        || {
            let mut ctx = context_of(0x20_0000);
            ctx.thread_id = 42;
            assert!(crate::imm32::ImmDisableIME(&mut ctx, 0));
            assert!(crate::imm32::ImmDisableIME(&mut ctx, 42));
            assert!(crate::imm32::ImmDisableIME(&mut ctx, u32::MAX));
            assert!(!crate::imm32::ImmDisableIME(&mut ctx, 99));
            assert!(crate::imm32::ImmDisableIme(&mut ctx, 0));
            assert!(!crate::imm32::ImmDisableIme(&mut ctx, 99));
        },
    );
}

#[test]
fn filtered_peek_delivers_timer_despite_unrelated_queued_msg() {
    in_own_process(
        concat!(
            module_path!(),
            "::filtered_peek_delivers_timer_despite_unrelated_queued_msg"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;
            ctx.thread_id = MAIN;

            let hwnd = 0x20030;
            make_window(hwnd, MAIN, 0x00cf_0000);
            // Leave an unrelated thread message in the main queue.
            assert!(PostThreadMessageA(ctx, MAIN, WM_USER, 1, 2));
            assert_ne!(
                SetTimer(ctx, HWND::from_raw(hwnd), crate::Uptr(1), 10, Ptr::new(0)).low(),
                0
            );
            crate::kernel32::Sleep(ctx, 25);
            assert!(PeekMessageA(
                ctx,
                Ptr::new(MSGP),
                HWND::from_raw(hwnd),
                0,
                0,
                PM_REMOVE
            ));
            let m: [u32; 7] = ctx.memory.read(MSGP);
            assert_eq!((m[0], m[1], m[2]), (hwnd, 0x0113, 1));
        },
    );
}

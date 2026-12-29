//! user32 fixes from the 2026-12-09 retro review, each failing before its fix: DefMDIChildProcA
//! (issue 1016), timers and DestroyWindow (1017, 1018), SetWindowPos's SWP_SHOWWINDOW and
//! SWP_HIDEWINDOW (1025), PostThreadMessage to a thread that doesn't exist (1028). Expected
//! values from Microsoft docs or Wine, cited per test.

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WM_SETTEXT: u32 = 0x000c;
const WM_GETTEXT: u32 = 0x000d;
const WM_NCCREATE: u32 = 0x0081;
const WS_POPUP: u32 = 0x8000_0000;
const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
    ctx
}

/// An invisible popup window of a class registered here (ANSI).
fn window(ctx: &mut Context) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, STR, b"retro\0");
    let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
    ctx.memory.write(WCX, wcx);
    RegisterClassExA(ctx, WCX);
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(STR),
        Ptr::new(0),
        WS_POPUP,
        0,
        0,
        CW::from_abi(64),
        CW::from_abi(48),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    hwnd
}

/// Issue 1016. Wine: dlls/user32/mdi.c DefMDIChildProcA ends in DefWindowProcA: an ANSI
/// WM_SETTEXT string is read as ANSI and WM_GETTEXT stores ANSI.
#[test]
fn def_mdi_child_proc_a_is_ansi() {
    in_own_process(
        concat!(module_path!(), "::def_mdi_child_proc_a_is_ansi"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            let text = STR + 0x100;
            crate::guest::write_bytes(&mut ctx.memory, text, b"abc\0");
            assert_eq!(
                DefMDIChildProcA(ctx, hwnd, Err(WM_SETTEXT), 0, text),
                1,
                "WM_SETTEXT: TRUE"
            );
            let buf = STR + 0x200;
            crate::guest::fill(&mut ctx.memory, buf, 16, 0xee);
            assert_eq!(DefMDIChildProcA(ctx, hwnd, Err(WM_GETTEXT), 16, buf), 3);
            assert_eq!(ctx.memory.read::<[u8; 5]>(buf), *b"abc\0\xee");
        },
    );
}

/// Issues 1017 and 1018. Wine: dlls/win32u/message.c NtUserSetTimer returns the timer's id
/// (TRUE for id 0) and clamps the elapse to USER_TIMER_MAXIMUM (0x7fffffff), so INFINITE never
/// comes due in practice; server/queue.c queue_cleanup_window frees a destroyed window's timers.
#[test]
fn timers_ids_elapse_and_destroy() {
    in_own_process(
        concat!(module_path!(), "::timers_ids_elapse_and_destroy"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            assert_eq!(
                SetTimer(ctx, hwnd, crate::Uptr(5), 0xffff_ffff, Ptr::new(0)).low(),
                5
            );
            assert_eq!(
                SetTimer(ctx, hwnd, crate::Uptr(0), 100, Ptr::new(0)).low(),
                1
            );
            // INFINITE isn't due now (it wrapped into the past and fired at every look).
            assert!(
                !super::misc::due_timers(true, |_, _| false)
                    .iter()
                    .any(|&(_, id, _, _)| id == 5)
            );
            assert!(KillTimer(ctx, hwnd, crate::Uptr(5)));
            // A handle that isn't a window: 0, ERROR_INVALID_WINDOW_HANDLE (Wine's set_win_timer).
            assert_eq!(
                SetTimer(
                    ctx,
                    HWND::from_raw(0x7777),
                    crate::Uptr(1),
                    100,
                    Ptr::new(0)
                )
                .low(),
                0
            );
            assert_eq!(crate::kernel32::last_error(), 1400);
            assert_eq!(
                SetTimer(ctx, hwnd, crate::Uptr(7), 100, Ptr::new(0)).low(),
                7
            );
            assert!(PostMessageA(ctx, hwnd, 0x0400, 1, 2));
            assert!(DestroyWindow(ctx, hwnd));
            // Its posted messages go with it (Wine: queue_cleanup_window).
            for _ in 0..20 {
                if !PeekMessageA(ctx, Ptr::new(STR + 0x500), HWND::null(), 0, 0, 1) {
                    break;
                }
                let m = ctx.memory.read::<[u32; 2]>(STR + 0x500);
                assert_ne!(
                    m,
                    [hwnd.to_raw(), 0x0400],
                    "the dead window's message stayed"
                );
            }
            assert!(
                !KillTimer(ctx, hwnd, crate::Uptr(7)),
                "the destroyed window's timer is gone"
            );
            assert!(
                !KillTimer(ctx, hwnd, crate::Uptr(0)),
                "the destroyed window's timer is gone"
            );
            assert_eq!(super::misc::next_timer_in(), None);
        },
    );
}

/// Issue 1025. Microsoft (SetWindowPos docs): SWP_SHOWWINDOW "Displays the window",
/// SWP_HIDEWINDOW "Hides the window", with SWP_NOMOVE | SWP_NOSIZE too (Wine:
/// dlls/win32u/window.c set_window_pos sets or clears WS_VISIBLE).
#[test]
fn set_window_pos_shows_and_hides() {
    in_own_process(
        concat!(module_path!(), "::set_window_pos_shows_and_hides"),
        || {
            const SWP_NOSIZE: u32 = 0x1;
            const SWP_NOMOVE: u32 = 0x2;
            const SWP_SHOWWINDOW: u32 = 0x40;
            const SWP_HIDEWINDOW: u32 = 0x80;
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            assert!(!IsWindowVisible(ctx, hwnd));
            let keep = SWP_NOMOVE | SWP_NOSIZE;
            assert!(SetWindowPos(
                ctx,
                hwnd,
                0,
                0,
                0,
                0,
                0,
                keep | SWP_SHOWWINDOW
            ));
            assert!(IsWindowVisible(ctx, hwnd));
            assert!(SetWindowPos(
                ctx,
                hwnd,
                0,
                0,
                0,
                0,
                0,
                keep | SWP_HIDEWINDOW
            ));
            assert!(!IsWindowVisible(ctx, hwnd));
        },
    );
}

/// Review of issue 1025. Wine: dlls/win32u/window.c set_window_pos shows the window at its new
/// rect: a hidden window sized and shown in one call is to be painted all over, the newly
/// exposed area included.
#[test]
fn set_window_pos_shows_at_the_new_size() {
    in_own_process(
        concat!(module_path!(), "::set_window_pos_shows_at_the_new_size"),
        || {
            const SWP_NOMOVE: u32 = 0x2;
            const SWP_SHOWWINDOW: u32 = 0x40;
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            assert!(SetWindowPos(
                ctx,
                hwnd,
                0,
                0,
                0,
                200,
                100,
                SWP_NOMOVE | SWP_SHOWWINDOW
            ));
            assert!(IsWindowVisible(ctx, hwnd));
            let r = STR + 0x400;
            assert!(GetUpdateRect(ctx, hwnd, Ptr::new(r), false));
            assert_eq!(ctx.memory.read::<[i32; 4]>(r), [0, 0, 200, 100]);
        },
    );
}

/// Issue 1028. Microsoft (PostThreadMessage docs): GetLastError is ERROR_INVALID_THREAD_ID
/// (1444) when idThread isn't a valid thread identifier (Wine: server send_message's
/// get_thread_from_id).
#[test]
fn post_thread_message_to_no_thread() {
    in_own_process(
        concat!(module_path!(), "::post_thread_message_to_no_thread"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::set_last_error(0);
            assert!(!PostThreadMessageA(ctx, 0x1234, 0x400, 0, 0));
            assert_eq!(crate::kernel32::last_error(), 1444);
            // The main thread is one.
            assert!(PostThreadMessageA(ctx, 1, 0x400, 0, 0));
        },
    );
}

/// Issue 1027. A class's cbWndExtra is capped at 4 KB a window (faked: Wine allocates any
/// size; a huge one asked for a Vec that big at each CreateWindowEx): the bytes past 4 KB
/// aren't there, as an index past cbWndExtra isn't.
#[test]
fn window_extra_is_capped() {
    in_own_process(concat!(module_path!(), "::window_extra_is_capped"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        crate::guest::write_bytes(&mut ctx.memory, STR, b"bigextra\0");
        let wcx: [u32; 12] = [
            48, 0x3, CALLBACK_4, 0, 0x1_0000, 0x40_0000, 0, 0, 6, 0, STR, 0,
        ];
        ctx.memory.write(WCX, wcx);
        assert_ne!(RegisterClassExA(ctx, WCX), 0);
        let hwnd = CreateWindowExA(
            ctx,
            0,
            Ptr::new(STR),
            Ptr::new(0),
            WS_POPUP,
            0,
            0,
            CW::from_abi(8),
            CW::from_abi(8),
            HWND::null(),
            0,
            0x40_0000,
            Ptr::new(0),
        );
        assert!(!hwnd.is_null());
        SetWindowLongA(ctx, hwnd, 0xffc, 5);
        assert_eq!(GetWindowLongA(ctx, hwnd, 0xffc), 5);
        SetWindowLongA(ctx, hwnd, 0x2000, 7);
        assert_eq!(GetWindowLongA(ctx, hwnd, 0x2000), 0);
    });
}

/// Issue 1023. Microsoft (IsWindow docs): FALSE for a handle that doesn't identify an existing
/// window; a destroyed window's handle doesn't (Wine: dlls/win32u/window.c is_window). The
/// first top-level window became the host window; destroyed, it isn't the host any more.
#[test]
fn destroyed_host_window_is_no_window() {
    in_own_process(
        concat!(module_path!(), "::destroyed_host_window_is_no_window"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            assert!(IsWindow(ctx, hwnd));
            assert!(DestroyWindow(ctx, hwnd));
            assert!(!IsWindow(ctx, hwnd));
            crate::kernel32::set_last_error(0);
            assert!(!PostMessageA(ctx, hwnd, 0x400, 0, 0));
            assert_eq!(crate::kernel32::last_error(), 1400);
        },
    );
}

/// Issue 1026. Wine: dlls/win32u/window.c client_to_screen: a child's client origin is its
/// parents' offsets added up, the top-level parent's client area at the screen origin here; a
/// child of the legacy host window (handle 1) maps like any other child.
#[test]
fn child_of_legacy_host_maps_points() {
    in_own_process(
        concat!(module_path!(), "::child_of_legacy_host_maps_points"),
        || {
            const WS_CHILD: u32 = 0x4000_0000;
            let mut ctx = context();
            let ctx = &mut ctx;
            let host = create_host_window("t", 64, 64);
            crate::guest::write_bytes(&mut ctx.memory, STR, b"kid\0");
            let wcx: [u32; 12] = [48, 0x3, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
            ctx.memory.write(WCX, wcx);
            assert_ne!(RegisterClassExA(ctx, WCX), 0);
            let child = CreateWindowExA(
                ctx,
                0,
                Ptr::new(STR),
                Ptr::new(0),
                WS_CHILD,
                10,
                20,
                CW::from_abi(8),
                CW::from_abi(8),
                host,
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!child.is_null());
            let pt = STR + 0x100;
            ctx.memory.write::<[i32; 2]>(pt, [1, 2]);
            assert!(ClientToScreen(ctx, child, pt));
            assert_eq!(ctx.memory.read::<[i32; 2]>(pt), [11, 22]);
        },
    );
}

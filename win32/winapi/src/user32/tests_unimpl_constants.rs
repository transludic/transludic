//! Issue 2224: unimpl.rs's constant stubs. FlashWindowEx's argument checks and result are
//! ported from Wine's dlls/user32/tests/win.c test_FlashWindowEx (10212-10260, Windows'
//! results); DestroyAcceleratorTable/DestroyCursor/DestroyIcon of NULL are FALSE (Wine:
//! dlls/win32u/menu.c NtUserDestroyAcceleratorTable and cursoricon.c NtUserDestroyCursor find no
//! object for a NULL handle).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const WM_NCCREATE: u32 = 0x0081;
const WS_POPUP: u32 = 0x8000_0000;
const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0100;
const FINFO: u32 = 0x1_0200;
const ERROR_NOACCESS: u32 = 998;
const ERROR_INVALID_PARAMETER: u32 = 87;
const FLASHW_TIMER: u32 = 4;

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

/// An invisible popup, never activated (win.c:10209).
fn window(ctx: &mut Context) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, STR, b"flash\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 6, 0, STR, 0];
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
        CW::from_abi(0),
        CW::from_abi(0),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    hwnd
}

fn flash(ctx: &mut Context, at: u32) -> (u32, u32) {
    crate::kernel32::set_last_error(0xdead_beef);
    let r = FlashWindowEx(ctx, at);
    (r, crate::kernel32::last_error())
}

#[test]
fn flash_window_ex_checks_and_result() {
    in_own_process(
        concat!(module_path!(), "::flash_window_ex_checks_and_result"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx).to_raw();
            // FLASHWINFO: cbSize, hwnd, dwFlags, uCount, dwTimeout.
            ctx.memory
                .write::<[u32; 5]>(FINFO, [20, 0, FLASHW_TIMER, 3, 200]);
            assert_eq!(flash(ctx, FINFO), (0, ERROR_INVALID_PARAMETER), "no window");
            assert_eq!(flash(ctx, 0), (0, ERROR_NOACCESS), "NULL FLASHWINFO");
            ctx.memory.write::<u32>(FINFO + 4, hwnd);
            assert_eq!(
                flash(ctx, FINFO).0,
                0,
                "previous window state should not be active"
            );
            for size in [19, 21] {
                ctx.memory.write::<u32>(FINFO, size);
                assert_eq!(
                    flash(ctx, FINFO),
                    (0, ERROR_INVALID_PARAMETER),
                    "cbSize {size}"
                );
            }
            ctx.memory.write::<u32>(FINFO, 20);
            DestroyWindow(ctx, HWND::from_raw(hwnd));
            assert_eq!(
                flash(ctx, FINFO),
                (0, ERROR_INVALID_PARAMETER),
                "destroyed window"
            );
            assert_eq!(
                ctx.memory.read::<[u32; 5]>(FINFO),
                [20, hwnd, FLASHW_TIMER, 3, 200],
                "FLASHWINFO unchanged"
            );
        },
    );
}

#[test]
fn destroy_null_handles_fail() {
    in_own_process(
        concat!(module_path!(), "::destroy_null_handles_fail"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            assert_eq!(DestroyAcceleratorTable(ctx, 0), 0);
            assert_eq!(DestroyCursor(ctx, 0), 0);
            assert_eq!(DestroyIcon(ctx, 0), 0);
        },
    );
}

/// Issue 2276: the legacy host window (handle 1, no table record; sdl2's and the default
/// RegisterClass path's) is always shown and is GetActiveWindow before any activation, so its
/// caption was drawn active: TRUE ("nonzero if the window caption was drawn as active before
/// the call", Microsoft's FlashWindowEx documentation; win.c test_FlashWindowEx's FALSE is for
/// a hidden, never-activated popup).
#[test]
fn flash_window_ex_host_window_is_active() {
    in_own_process(
        concat!(module_path!(), "::flash_window_ex_host_window_is_active"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = crate::user32::create_host_window("t", 16, 16).to_raw();
            ctx.memory
                .write::<[u32; 5]>(FINFO, [20, hwnd, FLASHW_TIMER, 3, 200]);
            assert_eq!(flash(ctx, FINFO).0, 1, "host window caption active");
        },
    );
}

/// A shown table window made active: its caption was drawn active, TRUE (Microsoft's
/// FlashWindowEx documentation); pins a caption_active that never says active.
#[test]
fn flash_window_ex_active_window_is_active() {
    in_own_process(
        concat!(module_path!(), "::flash_window_ex_active_window_is_active"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let hwnd = window(ctx);
            ShowWindow(ctx, hwnd, 5); // SW_SHOW
            SetActiveWindow(ctx, hwnd);
            assert_eq!(GetActiveWindow(ctx).to_raw(), hwnd.to_raw());
            ctx.memory
                .write::<[u32; 5]>(FINFO, [20, hwnd.to_raw(), FLASHW_TIMER, 3, 200]);
            assert_eq!(flash(ctx, FINFO).0, 1, "active window caption active");
        },
    );
}

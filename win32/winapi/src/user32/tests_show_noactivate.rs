//! ShowWindow(SW_SHOWNOACTIVATE) restores a minimized or maximized window, as SW_RESTORE does.
//! Expected values from Wine's dlls/win32u/window.c window_min_maximize (SW_SHOWNOACTIVATE
//! falls through to SW_SHOWNORMAL/SW_RESTORE: WS_MINIMIZE and WS_MAXIMIZE cleared) and
//! show_window (SW_SHOWNOACTIVATE of a minimized or maximized window: window_min_maximize).
//! Before, a minimized window kept WS_MINIMIZE, so DefWindowProc's next WM_WINDOWPOSCHANGED
//! sent WM_SIZE(SIZE_MINIMIZED, 0).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const STR: u32 = 0x1_0000;
const WCX: u32 = 0x1_0900;
const WM_NCCREATE: u32 = 0x81;
const WS_OVERLAPPEDWINDOW: u32 = 0x00cf_0000;
const SW_SHOWNOACTIVATE: u32 = 4;
const SW_MINIMIZE: u32 = 6;
const SW_SHOWMAXIMIZED: u32 = 3;

fn context() -> Context {
    let ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ctx
}

#[test]
fn show_noactivate_restores() {
    in_own_process(
        concat!(module_path!(), "::show_noactivate_restores"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
                    ctx.cpu.regs.eax = u32::from(matches!(a[1], WM_NCCREATE | 0x13)); // and WM_QUERYOPEN
                }))
            });
            let name = STR + 0x400;
            crate::guest::write_bytes(&mut ctx.memory, name, b"ShowNoActivate\0");
            let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, 0x40_0000, 0, 0, 0, 0, name, 0];
            ctx.memory.write(WCX, wcx);
            RegisterClassExA(ctx, WCX);
            let h = CreateWindowExA(
                ctx,
                0,
                Ptr::new(name),
                Ptr::new(0),
                WS_OVERLAPPEDWINDOW,
                10,
                10,
                CW::from_abi(200),
                CW::from_abi(150),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!h.is_null());

            ShowWindow(ctx, h, SW_MINIMIZE);
            assert!(IsIconic(ctx, h));
            ShowWindow(ctx, h, SW_SHOWNOACTIVATE);
            assert!(!IsIconic(ctx, h));
            assert!(!IsZoomed(ctx, h));

            ShowWindow(ctx, h, SW_SHOWMAXIMIZED);
            assert!(IsZoomed(ctx, h));
            ShowWindow(ctx, h, SW_SHOWNOACTIVATE);
            assert!(!IsZoomed(ctx, h));
            assert!(!IsIconic(ctx, h));
        },
    );
}

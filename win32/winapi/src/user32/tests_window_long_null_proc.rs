//! SetWindowLong(GWL_WNDPROC, 0) of a 32-bit program. Expected values: Wine 12.0-rc1,
//! testdata/null_proc.wine.txt (a 64-bit program's recording, null_proc.w64.wine.txt, has the
//! same rows: tests_window_long_ptr_kept_x64.rs).

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_1, CALLBACK_2, CALLBACK_4, ON_CALLBACK, context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0400;
const WCX: u32 = 0x1_0900;
const WM_NCCREATE: u32 = 0x81;
const WS_POPUP: u32 = 0x8000_0000;
const HINSTANCE: u32 = 0x40_0000;
const PROC: i32 = -4; // GWL_WNDPROC
const CLASS_PROC: i32 = -24; // GCL_WNDPROC
const UNTOUCHED: u32 = 0xdead_beef;

/// A popup window of an ANSI class whose procedure is CALLBACK_4.
fn window() -> (Context, HWND) {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"NullProc\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, HINSTANCE, 0, 0, 0, 0, NAME, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(&mut ctx, WCX), 0);
    let hwnd = CreateWindowExA(
        &mut ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        WS_POPUP,
        0,
        0,
        CW::from_abi(10),
        CW::from_abi(10),
        HWND::null(),
        0,
        HINSTANCE,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    (ctx, hwnd)
}

/// "class's own, A" and "class's own, W": the window keeps the procedure; after the W function
/// it is a Unicode window (also dlls/user32/tests/win.c 7426-7435).
#[test]
fn of_a_window_with_its_classs_procedure() {
    in_own_process(
        concat!(module_path!(), "::of_a_window_with_its_classs_procedure"),
        || {
            let (mut ctx, h) = window();
            let ctx = &mut ctx;
            crate::kernel32::set_last_error(UNTOUCHED);
            assert_eq!(SetWindowLongA(ctx, h, PROC, 0), CALLBACK_4);
            assert_eq!(crate::kernel32::last_error(), UNTOUCHED);
            assert_eq!(GetWindowLongA(ctx, h, PROC), CALLBACK_4);
            assert!(!IsWindowUnicode(ctx, h), "after A");
            let old = GetWindowLongW(ctx, h, PROC);
            assert_eq!(SetWindowLongW(ctx, h, PROC, 0), old);
            assert_eq!(crate::kernel32::last_error(), UNTOUCHED);
            assert_eq!(GetWindowLongA(ctx, h, PROC), CALLBACK_4);
            assert!(IsWindowUnicode(ctx, h), "after W");
        },
    );
}

/// "subclassed, NULL through A": the window has its class's procedure again.
#[test]
fn of_a_subclassed_window() {
    in_own_process(concat!(module_path!(), "::of_a_subclassed_window"), || {
        let (mut ctx, h) = window();
        let ctx = &mut ctx;
        SetWindowLongA(ctx, h, PROC, CALLBACK_1);
        crate::kernel32::set_last_error(UNTOUCHED);
        assert_eq!(SetWindowLongA(ctx, h, PROC, 0), CALLBACK_1);
        assert_eq!(crate::kernel32::last_error(), UNTOUCHED);
        assert_eq!(GetWindowLongA(ctx, h, PROC), CALLBACK_4);
    });
}

/// "subclassed, class changed, NULL through A": the class's procedure of now, not the one the
/// window was created with.
#[test]
fn after_the_class_got_another_procedure() {
    in_own_process(
        concat!(module_path!(), "::after_the_class_got_another_procedure"),
        || {
            let (mut ctx, h) = window();
            let ctx = &mut ctx;
            SetWindowLongA(ctx, h, PROC, CALLBACK_1);
            SetClassLongA(ctx, h, CLASS_PROC, CALLBACK_2);
            assert_eq!(SetWindowLongA(ctx, h, PROC, 0), CALLBACK_1);
            assert_eq!(GetWindowLongA(ctx, h, PROC), CALLBACK_2);
        },
    );
}

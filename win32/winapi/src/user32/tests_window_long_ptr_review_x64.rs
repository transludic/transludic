//! What a 64-bit program sees of Get/SetWindowLong and Get/SetWindowLongPtr beside
//! tests_window_long_ptr_x64.rs, through the Win64 wrappers. Expected values: Wine's
//! dlls/user32/tests/win.c test_set_window_long_size (its _WIN64 half) and
//! test_SetWindowLong, line by line below. A test marked "waits for" is
//! ignored until the named probe has run as a 64-bit program; its value is then taken from
//! the recording.
//!
//! UNCOMPILED: written while no build was allowed (review of 72d820dea), never run.

#![cfg(feature = "x64")]

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{CALLBACK_4, ON_CALLBACK, call_win64, context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0400;
const WCX: u32 = 0x1_0900;
const WM_NCCREATE: u32 = 0x81;
const WS_POPUP: u32 = 0x8000_0000;
const HINSTANCE: u32 = 0x40_0000;

const GWLP_WNDPROC: i32 = -4;
const GWLP_HINSTANCE: i32 = -6;
const GWLP_HWNDPARENT: i32 = -8;
const GWLP_ID: i32 = -12;
const GWLP_USERDATA: i32 = -21;

const UNTOUCHED: u32 = 0xdead_beef;
const ERROR_ACCESS_DENIED: u32 = 5;
const ERROR_INVALID_INDEX: u32 = 1413;

type Win64 = fn(&mut Context) -> runtime::Cont;

/// A call with the last error preset: its result and the last error after it. The index goes
/// in as a program passes an int, its sign in the low half only.
fn call(ctx: &mut Context, f: Win64, hwnd: u64, index: i32, value: u64) -> (u64, u32) {
    crate::kernel32::set_last_error(UNTOUCHED);
    let r = call_win64(ctx, f, &[hwnd, u64::from(index as u32), value]);
    (r, crate::kernel32::last_error())
}

/// A popup window of an ANSI class whose procedure is CALLBACK_4.
fn window() -> (Context, u64) {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"LongPtrReview\0");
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
    (ctx, u64::from(hwnd.to_raw()))
}

/// "It's not allowed to set or get 64-bit pointer values using 32-bit functions": 0 with
/// ERROR_INVALID_INDEX, and the value stays.
#[test]
fn long_functions_refuse_the_pointer_indices() {
    in_own_process(
        concat!(
            module_path!(),
            "::long_functions_refuse_the_pointer_indices"
        ),
        || {
            let (mut ctx, h) = window();
            let ctx = &mut ctx;
            // (win.c line, name, function, index, new value)
            let rows: [(u32, &str, Win64, i32, u64); 9] = [
                (7211, "GetA", GetWindowLongA_win64, GWLP_WNDPROC, 0),
                (
                    7218,
                    "SetA",
                    SetWindowLongA_win64,
                    GWLP_WNDPROC,
                    0xdead_beef,
                ),
                (7282, "GetA", GetWindowLongA_win64, GWLP_HINSTANCE, 0),
                (7286, "GetW", GetWindowLongW_win64, GWLP_HINSTANCE, 0),
                (7294, "SetA", SetWindowLongA_win64, GWLP_HINSTANCE, 1),
                (7298, "SetW", SetWindowLongW_win64, GWLP_HINSTANCE, 1),
                (7303, "GetA", GetWindowLongA_win64, GWLP_HWNDPARENT, 0),
                (7307, "SetA", SetWindowLongA_win64, GWLP_HWNDPARENT, 0),
                (7311, "SetW", SetWindowLongW_win64, GWLP_HWNDPARENT, 0),
            ];
            let before = [GWLP_WNDPROC, GWLP_HINSTANCE]
                .map(|i| call(ctx, GetWindowLongPtrA_win64, h, i, 0).0);
            assert_eq!(before, [u64::from(CALLBACK_4), u64::from(HINSTANCE)]);
            let mut wrong = Vec::new();
            for (line, name, f, index, value) in rows {
                let got = call(ctx, f, h, index, value);
                if got != (0, ERROR_INVALID_INDEX) {
                    wrong.push(format!("win.c {line} {name}({index}): {got:x?}"));
                }
            }
            let after = [GWLP_WNDPROC, GWLP_HINSTANCE]
                .map(|i| call(ctx, GetWindowLongPtrA_win64, h, i, 0).0);
            assert!(wrong.is_empty(), "{wrong:#?}");
            assert_eq!(after, before, "win.c 7221: a refused set changes nothing");
        },
    );
}

/// win.c 7266-7272: an id set with SetWindowLongPtr keeps its upper half; GetWindowLong has
/// the low one. -1: Wine 12.0-rc1 as a 64-bit program, probe/longptr_x64.w64.wine.txt,
/// "GetWindowLongPtr id".
#[test]
fn an_id_holds_eight_bytes() {
    in_own_process(concat!(module_path!(), "::an_id_holds_eight_bytes"), || {
        let (mut ctx, h) = window();
        let ctx = &mut ctx;
        let id = (1u64 << 32) | 123;
        call(ctx, SetWindowLongPtrA_win64, h, GWLP_ID, id);
        assert_eq!(call(ctx, GetWindowLongA_win64, h, GWLP_ID, 0).0, 123);
        assert_eq!(call(ctx, GetWindowLongW_win64, h, GWLP_ID, 0).0, 123);
        assert_eq!(call(ctx, GetWindowLongPtrA_win64, h, GWLP_ID, 0).0, id);
        let old = call(ctx, SetWindowLongPtrA_win64, h, GWLP_ID, u64::MAX).0;
        assert_eq!(old, id);
        assert_eq!(
            call(ctx, GetWindowLongPtrA_win64, h, GWLP_ID, 0).0,
            u64::MAX
        );
    });
}

/// win.c 7416-7424: a NULL procedure for a window that has its class's: the call returns the
/// procedure it had, leaves the last error alone, and the window keeps it.
#[test]
fn a_null_procedure_is_not_stored() {
    in_own_process(
        concat!(module_path!(), "::a_null_procedure_is_not_stored"),
        || {
            let (mut ctx, h) = window();
            let ctx = &mut ctx;
            let proc = u64::from(CALLBACK_4);
            assert_eq!(
                call(ctx, SetWindowLongPtrA_win64, h, GWLP_WNDPROC, 0),
                (proc, UNTOUCHED)
            );
            assert_eq!(
                call(ctx, GetWindowLongPtrA_win64, h, GWLP_WNDPROC, 0).0,
                proc
            );
            assert!(!IsWindowUnicode(ctx, HWND::from_raw(h as u32)));
        },
    );
}

/// SetWindowLong(GWLP_USERDATA) takes a LONG: all 8 bytes afterwards. Wine 12.0-rc1 as a
/// 64-bit program: probe/longptr_x64.w64.wine.txt, "GetWindowLongPtr userdata" (both rows).
#[test]
fn a_long_as_userdata() {
    in_own_process(concat!(module_path!(), "::a_long_as_userdata"), || {
        let (mut ctx, h) = window();
        let ctx = &mut ctx;
        for (long, whole) in [(0x99aa_bbcc, 0xffff_ffff_99aa_bbcc), (7, 7)] {
            let full = 0x1122_3344_5566_7788;
            call(ctx, SetWindowLongPtrA_win64, h, GWLP_USERDATA, full);
            let old = call(ctx, SetWindowLongA_win64, h, GWLP_USERDATA, long).0;
            assert_eq!(old, 0x5566_7788);
            let got = call(ctx, GetWindowLongPtrA_win64, h, GWLP_USERDATA, 0).0;
            assert_eq!(got, whole, "SetWindowLong({long:#x}): {got:#x}");
        }
    });
}

/// The desktop window's values can't be set.
#[test]
#[ignore = "waits for probe/winlong_review_x64.c, rows \"desktop\""]
fn the_desktop_window_refuses_a_set() {
    in_own_process(
        concat!(module_path!(), "::the_desktop_window_refuses_a_set"),
        || {
            let (mut ctx, _) = window();
            let ctx = &mut ctx;
            let desktop = u64::from(GetDesktopWindow(ctx).to_raw());
            for index in [GWLP_USERDATA, GWLP_ID, 0] {
                assert_eq!(
                    call(ctx, SetWindowLongPtrA_win64, desktop, index, 1),
                    (0, ERROR_ACCESS_DENIED),
                    "index {index}"
                );
            }
        },
    );
}

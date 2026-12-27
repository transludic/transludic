//! More of what a 64-bit program sees of Get/SetWindowLong and Get/SetWindowLongPtr, beside
//! tests_window_long_ptr_review_x64.rs. Expected values: Wine 12.0-rc1 as a 64-bit program,
//! testdata/kept_x64.w64.wine.txt and testdata/null_proc.w64.wine.txt, and the lines of
//! dlls/user32/tests/win.c named below.

#![cfg(feature = "x64")]

use runtime::Context;

use crate::{
    FromABIParam, Ptr,
    test_util::{
        CALLBACK_1, CALLBACK_2, CALLBACK_4, ON_CALLBACK, call_win64, context_of, in_own_process,
    },
    user32::*,
};

const NAME: u32 = 0x1_0400;
const WCX: u32 = 0x1_0900;
const WM_NCCREATE: u32 = 0x81;
const WS_POPUP: u32 = 0x8000_0000;
const HINSTANCE: u32 = 0x40_0000;
const GWLP_WNDPROC: i32 = -4;
const GWLP_HWNDPARENT: i32 = -8;
const GWLP_ID: i32 = -12;
const GWLP_USERDATA: i32 = -21;
const GCLP_WNDPROC: i32 = -24;
const HWND_BROADCAST: u64 = 0xffff;
const UNTOUCHED: u32 = 0xdead_beef;
const ERROR_INVALID_PARAMETER: u32 = 87;
const ERROR_INVALID_WINDOW_HANDLE: u32 = 1400;
const ERROR_INVALID_INDEX: u32 = 1413;

type Win64 = fn(&mut Context) -> runtime::Cont;

fn call(ctx: &mut Context, f: Win64, hwnd: u64, index: i32, value: u64) -> (u64, u32) {
    crate::kernel32::set_last_error(UNTOUCHED);
    let r = call_win64(ctx, f, &[hwnd, u64::from(index as u32), value]);
    (r, crate::kernel32::last_error())
}

fn create(ctx: &mut Context, style: u32, parent: HWND, id: u32) -> u64 {
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(10),
        CW::from_abi(10),
        parent,
        id,
        HINSTANCE,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    u64::from(hwnd.to_raw())
}

fn window() -> (Context, u64) {
    let mut ctx = context_of(0x20_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a| {
            ctx.cpu.regs.eax = u32::from(a[1] == WM_NCCREATE);
        }))
    });
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"LongPtrKept\0");
    let wcx: [u32; 12] = [48, 0, CALLBACK_4, 0, 0, HINSTANCE, 0, 0, 0, 0, NAME, 0];
    ctx.memory.write(WCX, wcx);
    assert_ne!(RegisterClassExA(&mut ctx, WCX), 0);
    let h = create(&mut ctx, WS_POPUP, HWND::null(), 0);
    (ctx, h)
}

/// As long_functions_refuse_the_pointer_indices: the W and A twins win.c has no line
/// for (test_set_window_long_size's rule: "It's not allowed to set or get 64-bit pointer
/// values using 32-bit functions").
#[test]
fn the_other_twins_refuse_too() {
    in_own_process(
        concat!(module_path!(), "::the_other_twins_refuse_too"),
        || {
            let (mut ctx, h) = window();
            let ctx = &mut ctx;
            let rows: [(Win64, i32); 3] = [
                (GetWindowLongW_win64, GWLP_WNDPROC),
                (SetWindowLongW_win64, GWLP_WNDPROC),
                (GetWindowLongW_win64, GWLP_HWNDPARENT),
            ];
            for (n, (f, index)) in rows.into_iter().enumerate() {
                assert_eq!(
                    call(ctx, f, h, index, 1),
                    (0, ERROR_INVALID_INDEX),
                    "row {n}"
                );
            }
            // A refused set doesn't change the window's kind either.
            assert!(!IsWindowUnicode(ctx, HWND::from_raw(h as u32)));
        },
    );
}

/// The 32-bit program keeps what it had: these are its only functions for the procedure.
#[test]
fn a_32_bit_program_still_reads_the_procedure() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_32_bit_program_still_reads_the_procedure"
        ),
        || {
            let (mut ctx, h) = window();
            let hwnd = HWND::from_raw(h as u32);
            assert_eq!(GetWindowLongA(&mut ctx, hwnd, GWLP_WNDPROC), CALLBACK_4);
            assert_eq!(
                SetWindowLongA(&mut ctx, hwnd, GWLP_WNDPROC, CALLBACK_1),
                CALLBACK_4
            );
            assert_eq!(GetWindowLongA(&mut ctx, hwnd, GWLP_WNDPROC), CALLBACK_1);
        },
    );
}

/// win.c 7426-7435, and null_proc.w64.wine.txt, "class's own, W": the window is Unicode after it.
#[test]
fn a_null_procedure_through_w() {
    in_own_process(
        concat!(module_path!(), "::a_null_procedure_through_w"),
        || {
            let (mut ctx, h) = window();
            let ctx = &mut ctx;
            let old = call(ctx, GetWindowLongPtrW_win64, h, GWLP_WNDPROC, 0).0;
            assert_eq!(
                call(ctx, SetWindowLongPtrW_win64, h, GWLP_WNDPROC, 0),
                (old, UNTOUCHED)
            );
            assert!(IsWindowUnicode(ctx, HWND::from_raw(h as u32)));
        },
    );
}

/// null_proc.w64.wine.txt, "subclassed, NULL through A" and "subclassed, class changed, NULL
/// through A": the window has the procedure its class has now.
#[test]
fn a_null_procedure_after_subclassing() {
    in_own_process(
        concat!(module_path!(), "::a_null_procedure_after_subclassing"),
        || {
            let (mut ctx, h) = window();
            let ctx = &mut ctx;
            let other = u64::from(CALLBACK_1);
            let null_after_other = |ctx: &mut Context| {
                call(ctx, SetWindowLongPtrA_win64, h, GWLP_WNDPROC, other);
                assert_eq!(
                    call(ctx, SetWindowLongPtrA_win64, h, GWLP_WNDPROC, 0),
                    (other, UNTOUCHED)
                );
                call(ctx, GetWindowLongPtrA_win64, h, GWLP_WNDPROC, 0).0
            };
            assert_eq!(null_after_other(ctx), u64::from(CALLBACK_4));
            call(
                ctx,
                SetClassLongPtrA_win64,
                h,
                GCLP_WNDPROC,
                CALLBACK_2.into(),
            );
            assert_eq!(null_after_other(ctx), u64::from(CALLBACK_2));
        },
    );
}

/// HWND_BROADCAST is no window: kept_x64.w64.wine.txt, "broadcast, set" and "broadcast, get".
#[test]
fn a_set_on_the_broadcast_handle() {
    in_own_process(
        concat!(module_path!(), "::a_set_on_the_broadcast_handle"),
        || {
            let (mut ctx, _) = window();
            for index in [GWLP_USERDATA, GWLP_ID, 0] {
                assert_eq!(
                    call(&mut ctx, SetWindowLongPtrA_win64, HWND_BROADCAST, index, 1),
                    (0, ERROR_INVALID_PARAMETER),
                    "set {index}"
                );
                assert_eq!(
                    call(&mut ctx, GetWindowLongPtrA_win64, HWND_BROADCAST, index, 0),
                    (0, ERROR_INVALID_WINDOW_HANDLE),
                    "get {index}"
                );
            }
        },
    );
}

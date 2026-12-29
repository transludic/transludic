//! MSG as a 64-bit program has it (issue 3526): GetMessage, PeekMessage, TranslateMessage and
//! TranslateAccelerator's readers go through user32/layout.rs. Offsets:
//! testdata/user32_64_layout.w64.wine.txt. The 32-bit twin holds the 28-byte layout.

use runtime::Context;

#[cfg(feature = "x64")]
use crate::test_util::call_win64;
use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const CLASS: u32 = 0x1_0000;
const MSG_AT: u32 = 0x1_0400;
const HINSTANCE: u32 = 0x40_0000;
const WM_USER: u32 = 0x0400;
#[cfg(feature = "x64")]
const WM_TIMER: u32 = 0x0113;
const WS_POPUP: u32 = 0x8000_0000;
#[cfg(feature = "x64")]
const LAYOUT: &str = include_str!("testdata/user32_64_layout.w64.wine.txt");

fn setup() -> (Context, HWND) {
    let mut ctx = context_of(0x40_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x20_0000);
    crate::guest::write_bytes(&mut ctx.memory, CLASS, b"static\0");
    let h = CreateWindowExA(
        &mut ctx,
        0,
        Ptr::new(CLASS),
        Ptr::new(0),
        WS_POPUP,
        0,
        0,
        CW::from_abi(1),
        CW::from_abi(1),
        HWND::null(),
        0,
        HINSTANCE,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    while PeekMessageA(&mut ctx, Ptr::new(MSG_AT), HWND::null(), 0, 0, 1) {}
    ctx.memory.write(MSG_AT, [0xcccc_cccc_cccc_ccccu64; 7]);
    (ctx, h)
}

/// The recorded offset of a MSG field.
#[cfg(feature = "x64")]
fn offset(field: &str) -> u32 {
    let head = format!("  MSG.{field} at ");
    LAYOUT
        .lines()
        .find_map(|row| row.strip_prefix(&head))
        .and_then(|rest| rest.split(' ').next())
        .and_then(|n| n.parse().ok())
        .unwrap_or_else(|| panic!("no offset recorded for MSG.{field}"))
}

#[test]
fn a_32_bit_caller_gets_28_bytes() {
    in_own_process(
        concat!(module_path!(), "::a_32_bit_caller_gets_28_bytes"),
        || {
            let (mut ctx, h) = setup();
            assert!(PostMessageA(&mut ctx, h, WM_USER, 0x8000_0001, 0x8000_0002));
            assert_eq!(GetMessageA(&mut ctx, Ptr::new(MSG_AT), h, 0, 0), 1);
            let words: [u32; 4] = ctx.memory.read(MSG_AT);
            assert_eq!(words, [h.to_raw(), WM_USER, 0x8000_0001, 0x8000_0002]);
            assert_eq!(ctx.memory.read::<u32>(MSG_AT + 28), 0xcccc_cccc);
        },
    );
}

#[cfg(feature = "x64")]
#[test]
fn a_64_bit_caller_gets_48_bytes() {
    in_own_process(
        concat!(module_path!(), "::a_64_bit_caller_gets_48_bytes"),
        || {
            let (mut ctx, h) = setup();
            let hwnd = crate::guest::handle64(h.to_raw());
            let at = u64::from(MSG_AT);
            for get in [GetMessageA_win64, GetMessageW_win64] {
                assert!(PostMessageA(&mut ctx, h, WM_USER, 0x8000_0001, 0x8000_0002));
                assert_eq!(call_win64(&mut ctx, get, &[at, hwnd, 0, 0]), 1);
                let read = |ctx: &Context, field| ctx.memory.read::<u64>(MSG_AT + offset(field));
                assert_eq!(read(&ctx, "hwnd"), hwnd);
                assert_eq!(ctx.memory.read::<u32>(MSG_AT + offset("message")), WM_USER);
                assert_eq!(read(&ctx, "wParam"), 0x8000_0001);
                assert_eq!(read(&ctx, "lParam"), 0x8000_0002);
                assert_eq!(ctx.memory.read::<u32>(MSG_AT + 48), 0xcccc_cccc);
            }
            // PeekMessage, and DispatchMessage reading what it stored.
            for (peek, dispatch) in [
                (
                    PeekMessageA_win64 as fn(&mut Context) -> runtime::Cont,
                    DispatchMessageA_win64 as fn(&mut Context) -> runtime::Cont,
                ),
                (PeekMessageW_win64, DispatchMessageW_win64),
            ] {
                assert!(PostMessageA(&mut ctx, h, WM_USER, 7, 8));
                assert_eq!(call_win64(&mut ctx, peek, &[at, 0, 0, 0, 1]) as u32, 1);
                assert_eq!(ctx.memory.read::<u32>(MSG_AT + offset("message")), WM_USER);
                call_win64(&mut ctx, dispatch, &[at]);
            }
        },
    );
}

/// A MSG that doesn't all fit in guest memory: nothing is written and the message stays.
#[cfg(feature = "x64")]
#[test]
fn a_short_buffer_takes_no_message() {
    in_own_process(
        concat!(module_path!(), "::a_short_buffer_takes_no_message"),
        || {
            let (mut ctx, h) = setup();
            let hwnd = crate::guest::handle64(h.to_raw());
            assert!(PostMessageA(&mut ctx, h, WM_USER, 0, 0));
            // 40 bytes before the end: room for 28, not for 48.
            let end = 0x40_0000u64 - 40;
            assert_eq!(
                call_win64(&mut ctx, GetMessageA_win64, &[end, hwnd, 0, 0]) as u32,
                u32::MAX
            );
            let at = u64::from(MSG_AT);
            assert_eq!(
                call_win64(&mut ctx, GetMessageA_win64, &[at, hwnd, 0, 0]),
                1
            );
        },
    );
}

/// A WM_TIMER's id is the program's own UINT_PTR: -1 stays -1.
#[cfg(feature = "x64")]
#[test]
fn a_timer_id_of_minus_1_is_whole() {
    in_own_process(
        concat!(module_path!(), "::a_timer_id_of_minus_1_is_whole"),
        || {
            let (mut ctx, h) = setup();
            let hwnd = crate::guest::handle64(h.to_raw());
            SetTimer(&mut ctx, h, crate::Uptr(u64::MAX), 10, Ptr::new(0));
            let at = u64::from(MSG_AT);
            assert_eq!(
                call_win64(&mut ctx, GetMessageA_win64, &[at, hwnd, 0, 0]),
                1
            );
            assert_eq!(ctx.memory.read::<u32>(MSG_AT + offset("message")), WM_TIMER);
            assert_eq!(ctx.memory.read::<u64>(MSG_AT + offset("wParam")), u64::MAX);
        },
    );
}

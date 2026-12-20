//! The ListBox control's messages. Expected values are Wine's own checks, ported from
//! dlls/user32/tests/listbox.c (check, check_item_height's ownerdraw part, test_itemfrompoint,
//! test_listbox_height).

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const NAME: u32 = 0x1_0000;
const STRS: u32 = 0x1_1000;
const RECTP: u32 = 0x1_2000;
const LB_ERR: u32 = u32::MAX;
const LBS_STANDARD_NOSORT: u32 = 0x1 | 0x0020_0000 | 0x0080_0000; // (LBS_STANDARD & ~LBS_SORT)
const LBS_MULTIPLESEL: u32 = 0x8;
const LBS_EXTENDEDSEL: u32 = 0x800;
const LBS_NOSEL: u32 = 0x4000;
const LBS_NOINTEGRALHEIGHT: u32 = 0x100;

const STRINGS: [&[u8]; 4] = [
    b"First added",
    b"Second added",
    b"Third added",
    b"Fourth added",
];

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
    for (i, s) in STRINGS.iter().enumerate() {
        let at = STRS + 0x100 * i as u32;
        crate::guest::write_bytes(&mut ctx.memory, at, s);
        ctx.memory.write::<u8>(at + s.len() as u32, 0);
    }
}

fn listbox(ctx: &mut runtime::Context, style: u32, h: u32, fill: bool) -> u32 {
    crate::guest::write_bytes(&mut ctx.memory, NAME, b"LISTBOX\0");
    let hwnd = CreateWindowExA(
        ctx,
        0,
        Ptr::new(NAME),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(h),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!hwnd.is_null());
    if fill {
        for i in 0..4 {
            send_message(ctx, hwnd.to_raw(), 0x180, 0, STRS + 0x100 * i);
        }
    }
    hwnd.to_raw()
}

/// (LB_GETCURSEL, LB_GETANCHORINDEX, LB_GETCARETINDEX, LB_GETSELCOUNT)
fn query(ctx: &mut runtime::Context, h: u32) -> [u32; 4] {
    [0x188, 0x19d, 0x19f, 0x190].map(|m| send_message(ctx, h, m, 0, 0))
}

const E: u32 = LB_ERR;

/// Wine's check(): the initial state, a click on item 1, VK_DOWN, then (on a fresh list)
/// LB_SELITEMRANGE(TRUE, 1..2).
fn check(ctx: &mut runtime::Context, style: u32, want: [[u32; 4]; 4]) {
    let h = listbox(ctx, LBS_STANDARD_NOSORT | style, 100, true);
    assert_eq!(query(ctx, h), want[0], "style {style:#x} init");
    assert_eq!(send_message(ctx, h, 0x198, 1, RECTP), 1);
    let (x, y) = (
        ctx.memory.read::<i32>(RECTP),
        ctx.memory.read::<i32>(RECTP + 4),
    );
    let lp = (x as u32 & 0xffff) | ((y as u32) << 16);
    send_message(ctx, h, 0x201, 1, lp);
    send_message(ctx, h, 0x202, 0, lp);
    assert_eq!(query(ctx, h), want[1], "style {style:#x} click");
    send_message(ctx, h, 0x100, 0x28, 1);
    assert_eq!(query(ctx, h), want[2], "style {style:#x} step");
    DestroyWindow(ctx, HWND::from_raw(h));
    let h = listbox(ctx, LBS_STANDARD_NOSORT | style, 100, true);
    send_message(ctx, h, 0x19b, 1, 1 | (2 << 16));
    assert_eq!(query(ctx, h), want[3], "style {style:#x} sel");
    // LB_GETTEXT (A) and LB_GETTEXTLEN; an invalid delete removes nothing.
    for (i, s) in STRINGS.iter().enumerate() {
        assert_eq!(send_message(ctx, h, 0x18a, i as u32, 0), s.len() as u32);
        assert_eq!(send_message(ctx, h, 0x189, i as u32, RECTP), s.len() as u32);
        assert_eq!(
            crate::guest::bytes(&ctx.memory, RECTP, s.len()).unwrap(),
            *s
        );
    }
    assert_eq!(send_message(ctx, h, 0x18b, 0, 0), 4);
    assert_eq!(send_message(ctx, h, 0x182, u32::MAX, 0), LB_ERR);
    assert_eq!(send_message(ctx, h, 0x182, 4, 0), LB_ERR);
    assert_eq!(send_message(ctx, h, 0x18b, 0, 0), 4);
    DestroyWindow(ctx, HWND::from_raw(h));
}

#[test]
fn listbox_selection_styles() {
    in_own_process(
        concat!(module_path!(), "::listbox_selection_styles"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let ss = [[E, E, 0, E], [1, 1, 1, E], [2, 2, 2, E], [E, E, 0, E]];
            let ms = [[0, E, 0, 0], [1, 1, 1, 1], [2, 1, 2, 1], [0, E, 0, 2]];
            let es = [[0, E, 0, 0], [1, 1, 1, 1], [2, 2, 2, 1], [0, E, 0, 2]];
            check(ctx, 0, ss);
            check(ctx, LBS_NOSEL, ss);
            check(ctx, LBS_MULTIPLESEL, ms);
            check(ctx, LBS_MULTIPLESEL | LBS_NOSEL, ss);
            check(ctx, LBS_EXTENDEDSEL, es);
            check(ctx, LBS_EXTENDEDSEL | LBS_NOSEL, ss);
            check(ctx, LBS_EXTENDEDSEL | LBS_MULTIPLESEL, es);
        },
    );
}

#[test]
fn listbox_item_height_and_point() {
    in_own_process(
        concat!(module_path!(), "::listbox_item_height_and_point"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            // test_listbox_height
            let h = listbox(ctx, 0, 100, false);
            send_message(ctx, h, 0x180, 0, STRS);
            assert_eq!(send_message(ctx, h, 0x1a0, 0, 20), 0);
            assert_eq!(send_message(ctx, h, 0x1a1, 0, 0), 20);
            assert_eq!(send_message(ctx, h, 0x1a0, 0, 30 << 16), LB_ERR);
            assert_eq!(send_message(ctx, h, 0x1a0, 0, 0x100), LB_ERR);
            assert_eq!(send_message(ctx, h, 0x1a0, 0, 0xff), 0);
            assert_eq!(send_message(ctx, h, 0x1a1, 0, 0), 0xff);
            DestroyWindow(ctx, HWND::from_raw(h));
            // test_itemfrompoint
            let h = listbox(ctx, 0x8000_0000 | LBS_NOINTEGRALHEIGHT, 100, false);
            assert_eq!(send_message(ctx, h, 0x1a9, 0, 30 | (30 << 16)), 0x1ffff);
            assert_eq!(send_message(ctx, h, 0x180, 0, STRS), 0);
            assert_eq!(send_message(ctx, h, 0x180, 0, STRS + 0x100), 1);
            let ih = send_message(ctx, h, 0x1a1, 0, 0);
            assert!(ih > 15 && ih < 30, "item height {ih}");
            assert_eq!(send_message(ctx, h, 0x1a9, 0, 30 | (ih + 2) << 16), 1);
            assert_eq!(send_message(ctx, h, 0x1a9, 0, 30 | (601 << 16)), 0x10001);
            // check_item_height's owner-draw variable list: the font's height at any index.
            let v = listbox(ctx, 0x20, 100, false);
            assert_eq!(send_message(ctx, v, 0x1a1, 5, 0), ih);
            assert_eq!(send_message(ctx, v, 0x1a1, (-5i32) as u32, 0), ih);
            // test_ownerdraw: FIXED overrides VARIABLE; LB_SETITEMHEIGHT ignores the index.
            let f = listbox(ctx, 0x30, 100, false);
            assert_eq!(send_message(ctx, f, 0x181, u32::MAX, 0), 0);
            assert_eq!(send_message(ctx, f, 0x181, u32::MAX, 0), 1);
            assert_eq!(send_message(ctx, f, 0x1a0, 0, 13), 0);
            assert_eq!(send_message(ctx, f, 0x1a1, 0, 0), 13);
            assert_eq!(send_message(ctx, f, 0x1a0, 1, 42), 0);
            assert_eq!(send_message(ctx, f, 0x1a1, 0, 0), 42);
            assert_eq!(send_message(ctx, f, 0x1a1, 1, 0), 42);
        },
    );
}

/// test_init_storage (the reserved count only grows) and test_LB_FINDSTRING's "[" entries.
#[test]
fn listbox_storage_and_find() {
    in_own_process(
        concat!(module_path!(), "::listbox_storage_and_find"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);
            let h = listbox(ctx, 0, 100, false);
            let size = send_message(ctx, h, 0x1a8, 100, 0);
            assert!(size >= 100);
            assert_eq!(send_message(ctx, h, 0x1a8, 0, 0), size);
            assert_eq!(send_message(ctx, h, 0x1a8, size, 0), size);
            assert_eq!(send_message(ctx, h, 0x1a8, 42, 0), size);
            put_w(ctx, STRS, "abc");
            put_w(ctx, STRS + 0x100, "[abc]");
            put_w(ctx, STRS + 0x200, "[-abc-]");
            let l = listbox(ctx, 0, 100, false);
            for i in 0..3 {
                send_w(ctx, l, 0x180, 0, STRS + 0x100 * i);
            }
            assert_eq!(send_w(ctx, l, 0x18f, u32::MAX, STRS), 0);
            assert_eq!(send_w(ctx, l, 0x18f, 0, STRS), 1);
            assert_eq!(send_w(ctx, l, 0x18f, 1, STRS), 2);
            // (Windows; todo_wine in Wine's test)
            assert_eq!(send_w(ctx, l, 0x1a2, 0, STRS), 0);
            assert_eq!(send_w(ctx, l, 0x1a2, 1, STRS), 0);
            // The same strings in a sorted list (LBS_SORT | LBS_HASSTRINGS): "abc" sorts first.
            let s = listbox(ctx, 0x2 | 0x40, 100, false);
            for i in [2, 1, 0] {
                send_w(ctx, s, 0x180, 0, STRS + 0x100 * i);
            }
            for from in [u32::MAX, 0, 1] {
                assert_eq!(send_w(ctx, s, 0x1a2, from, STRS), 0);
            }
            assert_eq!(send_w(ctx, s, 0x18f, 0, STRS), 1);
            assert_eq!(send_w(ctx, s, 0x18f, 1, STRS), 2);
        },
    );
}

fn put_w(ctx: &mut runtime::Context, at: u32, s: &str) {
    let mut b: Vec<u8> = s.encode_utf16().flat_map(|c| c.to_le_bytes()).collect();
    b.extend_from_slice(&[0, 0]);
    crate::guest::write_bytes(&mut ctx.memory, at, &b);
}

fn send_w(ctx: &mut runtime::Context, h: u32, m: u32, w: u32, l: u32) -> u32 {
    crate::user32::wnd::send_kind(true, || send_message(ctx, h, m, w, l))
}

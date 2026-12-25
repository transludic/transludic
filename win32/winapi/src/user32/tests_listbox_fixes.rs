//! Unit tests for ListBox WM_SETREDRAW dirty tracking and LB_SETCURSEL scroll sync + LBS_NOSEL.

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const WS_BORDER: u32 = 0x0080_0000;
const LBS_NOTIFY: u32 = 0x0001;
const LBS_NOINTEGRALHEIGHT: u32 = 0x0100;
const LBS_NOSEL: u32 = 0x4000;
const SB_VERT: i32 = 1;

const WM_SETREDRAW: u32 = 0x000b;
const LB_ADDSTRING: u32 = 0x0180;
const LB_SETCURSEL: u32 = 0x0186;
const LB_GETSEL: u32 = 0x0187;
const LB_GETCURSEL: u32 = 0x0188;
const LB_GETCOUNT: u32 = 0x018b;
const LB_SETITEMHEIGHT: u32 = 0x01a0;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
}

fn write_cstr(ctx: &mut runtime::Context, at: u32, s: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, at, s);
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

fn make_listbox(ctx: &mut runtime::Context, style: u32, parent: HWND) -> HWND {
    write_cstr(ctx, 0x1_0000, b"LISTBOX");
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(0x1_0000),
        Ptr::new(0),
        style,
        0,
        0,
        CW::from_abi(100),
        CW::from_abi(100),
        parent,
        if parent.is_null() { 0 } else { 1 },
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    for (i, item) in [&b"zero"[..], b"one", b"two", b"three"].iter().enumerate() {
        let p = 0x1_0100 + (i as u32) * 16;
        write_cstr(ctx, p, item);
        SendMessageA(ctx, h, LB_ADDSTRING, 0, p);
    }
    h
}

#[test]
fn listbox_setredraw_only_invalidates_when_dirty() {
    in_own_process(
        concat!(
            module_path!(),
            "::listbox_setredraw_only_invalidates_when_dirty"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            let lb = make_listbox(
                ctx,
                WS_POPUP | WS_VISIBLE | WS_VSCROLL | WS_BORDER | LBS_NOINTEGRALHEIGHT,
                HWND::null(),
            );
            // Clear initial update rect.
            ValidateRect(ctx, lb, Ptr::new(0));
            assert!(!GetUpdateRect(ctx, lb, Ptr::new(0), false));

            // Disable redraw, issue read-only query, re-enable redraw -> must stay valid!
            SendMessageA(ctx, lb, WM_SETREDRAW, 0, 0);
            assert_eq!(SendMessageA(ctx, lb, LB_GETCOUNT, 0, 0), 4);
            SendMessageA(ctx, lb, WM_SETREDRAW, 1, 0);
            assert!(!GetUpdateRect(ctx, lb, Ptr::new(0), false));

            // Disable redraw, mutate list, re-enable redraw -> must invalidate!
            SendMessageA(ctx, lb, WM_SETREDRAW, 0, 0);
            write_cstr(ctx, 0x1_0200, b"four");
            SendMessageA(ctx, lb, LB_ADDSTRING, 0, 0x1_0200);
            assert!(!GetUpdateRect(ctx, lb, Ptr::new(0), false));
            SendMessageA(ctx, lb, WM_SETREDRAW, 1, 0);
            assert!(GetUpdateRect(ctx, lb, Ptr::new(0), false));

            DestroyWindow(ctx, lb);
        },
    );
}

#[test]
fn listbox_setcursel_vscroll_and_nosel() {
    in_own_process(
        concat!(module_path!(), "::listbox_setcursel_vscroll_and_nosel"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            write_cstr(ctx, 0x1_0050, b"static");
            let parent = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_0050),
                Ptr::new(0),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                CW::from_abi(200),
                CW::from_abi(200),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            let lb = make_listbox(
                ctx,
                WS_CHILD | WS_VSCROLL | WS_BORDER | LBS_NOTIFY | LBS_NOINTEGRALHEIGHT,
                parent,
            );
            // 32px height -> ~3 items fit in 98px client height.
            assert_eq!(SendMessageA(ctx, lb, LB_SETITEMHEIGHT, 0, 32), 0);
            assert_eq!(SendMessageA(ctx, lb, LB_SETCURSEL, 2, 0), 2);
            assert_eq!(GetScrollPos(ctx, lb, SB_VERT), 0);
            assert_eq!(SendMessageA(ctx, lb, LB_SETCURSEL, 3, 0), 3);
            assert_eq!(GetScrollPos(ctx, lb, SB_VERT), 1);
            DestroyWindow(ctx, lb);

            // LBS_NOSEL allows programmatic LB_SETCURSEL on Windows.
            let nosel = make_listbox(
                ctx,
                WS_POPUP | WS_VSCROLL | WS_BORDER | LBS_NOTIFY | LBS_NOSEL,
                HWND::null(),
            );
            assert_eq!(SendMessageA(ctx, nosel, LB_GETCURSEL, 0, 0), u32::MAX);
            assert_eq!(SendMessageA(ctx, nosel, LB_SETCURSEL, 2, 0), 2);
            assert_eq!(SendMessageA(ctx, nosel, LB_GETSEL, 2, 0), 1);
            assert_eq!(SendMessageA(ctx, nosel, LB_GETCURSEL, 0, 0), 2);
            assert_eq!(SendMessageA(ctx, nosel, LB_SETCURSEL, 3, 0), 3);
            assert_eq!(SendMessageA(ctx, nosel, LB_GETSEL, 3, 0), 1);
            assert_eq!(SendMessageA(ctx, nosel, LB_GETCURSEL, 0, 0), 3);
            assert_eq!(SendMessageA(ctx, nosel, LB_SETCURSEL, 99, 0), u32::MAX);
            DestroyWindow(ctx, nosel);
            DestroyWindow(ctx, parent);
        },
    );
}

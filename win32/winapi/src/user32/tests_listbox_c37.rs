//! Regression test for C37: an LBS_MULTICOLUMN list box updates SB_HORZ in columns
//! (and keeps SB_VERT range at 0..0) matching Wine's LISTBOX_UpdateScroll.

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WS_POPUP: u32 = 0x8000_0000;
const WS_HSCROLL: u32 = 0x0010_0000;
const WS_VSCROLL: u32 = 0x0020_0000;
const LBS_MULTICOLUMN: u32 = 0x0200;
const LBS_NOINTEGRALHEIGHT: u32 = 0x0100;
const LB_ADDSTRING: u32 = 0x0180;
const LB_SETTOPINDEX: u32 = 0x0197;
const LB_SETCOLUMNWIDTH: u32 = 0x0195;
const LB_SETITEMHEIGHT: u32 = 0x01a0;
const SB_HORZ: i32 = 0;
const SB_VERT: i32 = 1;
const SIF_ALL: u32 = 0x17;

fn read_scroll_info(ctx: &mut runtime::Context, hwnd: HWND, bar: i32) -> (i32, i32, u32, i32) {
    let si = 0x1_0400;
    ctx.memory.write::<u32>(si, 28); // cbSize
    ctx.memory.write::<u32>(si + 4, SIF_ALL); // fMask
    assert!(GetScrollInfo(ctx, hwnd, bar, si));
    let n_min = ctx.memory.read::<i32>(si + 8);
    let n_max = ctx.memory.read::<i32>(si + 12);
    let n_page = ctx.memory.read::<u32>(si + 16);
    let n_pos = ctx.memory.read::<i32>(si + 20);
    (n_min, n_max, n_page, n_pos)
}

#[test]
fn multicolumn_listbox_updates_horizontal_scrollbar_in_columns() {
    in_own_process(
        concat!(
            module_path!(),
            "::multicolumn_listbox_updates_horizontal_scrollbar_in_columns"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let ctx = &mut ctx;

            let cls = 0x1_0000;
            crate::guest::write_bytes(&mut ctx.memory, cls, b"ListBox\0");
            // Add scrollbar thicknesses so the client area is exactly 200x64.
            let sx = GetSystemMetrics(ctx, 2); // SM_CXVSCROLL
            let sy = GetSystemMetrics(ctx, 3); // SM_CYHSCROLL
            let hwnd = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls),
                Ptr::new(0),
                WS_POPUP | WS_HSCROLL | WS_VSCROLL | LBS_MULTICOLUMN | LBS_NOINTEGRALHEIGHT,
                0,
                0,
                CW::from_abi((200 + sx) as u32),
                CW::from_abi((64 + sy) as u32),
                HWND::null(),
                0,
                0,
                Ptr::new(0),
            );
            assert!(!hwnd.is_null());

            let rc = 0x1_0200;
            assert!(GetClientRect(ctx, hwnd, Ptr::new(rc)));
            assert_eq!(
                (
                    ctx.memory.read::<i32>(rc + 8),
                    ctx.memory.read::<i32>(rc + 12)
                ),
                (200, 64)
            );

            // 16px item height on 64px client height => 4 items/column;
            // 50px column width on 200px client width => 4 visible columns.
            SendMessageA(ctx, hwnd, LB_SETITEMHEIGHT, 0, 16);
            SendMessageA(ctx, hwnd, LB_SETCOLUMNWIDTH, 50, 0);

            let item = 0x1_0100;
            crate::guest::write_bytes(&mut ctx.memory, item, b"item\0");
            for _ in 0..24 {
                SendMessageA(ctx, hwnd, LB_ADDSTRING, 0, item);
            }
            // Scroll to item 8 => column 2.
            SendMessageA(ctx, hwnd, LB_SETTOPINDEX, 8, 0);

            let (h_min, h_max, h_page, h_pos) = read_scroll_info(ctx, hwnd, SB_HORZ);
            assert_eq!(h_min, 0);
            assert_eq!(
                h_max, 5,
                "SB_HORZ max must be (24 - 1) / 4 = 5 columns for LBS_MULTICOLUMN"
            );
            assert_eq!(h_page, 4, "SB_HORZ page must be 4 visible columns");
            assert_eq!(h_pos, 2, "SB_HORZ pos must be column 2");

            let (v_min, v_max, _, _) = read_scroll_info(ctx, hwnd, SB_VERT);
            assert_eq!(
                (v_min, v_max),
                (0, 0),
                "SB_VERT range must stay 0..0 for LBS_MULTICOLUMN"
            );

            assert!(DestroyWindow(ctx, hwnd));
        },
    );
}

//! CreateWindowEx's window rectangle from x, y, cx, cy (issue 1446). Expected values from Wine's
//! test, dlls/user32/tests/win.c test_CreateWindow 7043-7092 (Sizes_WndClass children of a popup
//! at 0,0): a negative size is 0, and right/bottom stop at 0x7fffffff instead of wrapping
//! (Wine: dlls/win32u/window.c create_window, "check for wraparound").

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const CLASS: u32 = 0x1_0000;
const RC: u32 = 0x1_0400;
const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;

fn create(ctx: &mut runtime::Context, style: u32, xywh: [i32; 4], parent: HWND) -> HWND {
    let [x, y, cx, cy] = xywh;
    let h = CreateWindowExA(
        ctx,
        0,
        Ptr::new(CLASS),
        Ptr::new(0),
        style,
        x,
        y,
        CW::from_abi(cx as u32),
        CW::from_abi(cy as u32),
        parent,
        0,
        0x40_0000,
        Ptr::new(0),
    );
    assert!(!h.is_null());
    h
}

fn rect(ctx: &mut runtime::Context, client: bool, h: HWND) -> [i32; 4] {
    let ok = if client {
        GetClientRect(ctx, h, Ptr::new(RC))
    } else {
        GetWindowRect(ctx, h, Ptr::new(RC))
    };
    assert!(ok);
    ctx.memory.read(RC)
}

#[test]
fn negative_and_huge_sizes() {
    in_own_process(concat!(module_path!(), "::negative_and_huge_sizes"), || {
        let mut ctx = context_of(0x20_0000);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
        let ctx = &mut ctx;
        crate::guest::write_bytes(&mut ctx.memory, CLASS, b"static\0");
        let parent = create(ctx, WS_POPUP, [0, 0, 100, 100], HWND::null());
        const MAX: i32 = 0x7fff_ffff;
        for (xywh, window, client) in [
            // win.c 7047-7051, 7057-7061: GetClientRect 0, 0 (the size clamped to 0).
            ([-20, -20, -10, -10], [-20, -20, -20, -20], [0, 0, 0, 0]),
            (
                [-300000, -300000, -200000, -200000],
                [-300000, -300000, -300000, -300000],
                [0, 0, 0, 0],
            ),
            // win.c 7068-7078 (expected_rect 10, 10, 110, 0x7fffffff).
            (
                [10, 10, 100, MAX],
                [10, 10, 110, MAX],
                [0, 0, 100, MAX - 10],
            ),
            // win.c 7080-7091 (expected_rect 20, 10, 0x7fffffff, 0x7fffffff).
            (
                [20, 10, MAX, MAX],
                [20, 10, MAX, MAX],
                [0, 0, MAX - 20, MAX - 10],
            ),
        ] {
            let h = create(ctx, WS_CHILD, xywh, parent);
            assert_eq!(rect(ctx, false, h), window, "GetWindowRect of {xywh:?}");
            assert_eq!(rect(ctx, true, h), client, "GetClientRect of {xywh:?}");
            assert!(DestroyWindow(ctx, h));
        }
    });
}

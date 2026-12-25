//! Regression tests for C11: clicking a BS_AUTORADIOBUTTON checks it and unchecks
//! every other radio button in the same WS_GROUP group, while leaving other groups
//! and non-radio controls untouched.
//! Wine: dlls/user32/button.c BUTTON_CheckAutoRadioButton, dlls/user32/tests/msg.c.

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_GROUP: u32 = 0x0002_0000;

const BS_AUTOCHECKBOX: u32 = 0x3;
const BS_AUTORADIOBUTTON: u32 = 0x9;

const BM_GETCHECK: u32 = 0x00f0;
const BM_SETCHECK: u32 = 0x00f1;
const BM_CLICK: u32 = 0x00f5;
const BST_UNCHECKED: u32 = 0x0000;
const BST_CHECKED: u32 = 0x0001;

const WM_KEYDOWN: u32 = 0x0100;
const WM_KEYUP: u32 = 0x0101;
const VK_SPACE: u32 = 0x20;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
}

fn write_cstr(ctx: &mut runtime::Context, at: u32, s: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, at, s);
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

fn create_ctrl(
    ctx: &mut runtime::Context,
    class: &[u8],
    title: &[u8],
    style: u32,
    parent: HWND,
    id: u32,
) -> HWND {
    let cls = 0x1_0000;
    let ttl = 0x1_0100;
    write_cstr(ctx, cls, class);
    write_cstr(ctx, ttl, title);
    CreateWindowExA(
        ctx,
        0,
        Ptr::new(cls),
        Ptr::new(ttl),
        style,
        0,
        0,
        CW::from_abi(80),
        CW::from_abi(24),
        parent,
        id,
        0x40_0000,
        Ptr::new(0),
    )
}

#[test]
fn autoradio_click_unchecks_siblings_in_group() {
    in_own_process(
        concat!(
            module_path!(),
            "::autoradio_click_unchecks_siblings_in_group"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            let parent = create_ctrl(
                ctx,
                b"Static",
                b"dlg",
                WS_POPUP | WS_VISIBLE,
                HWND::null(),
                0,
            );
            assert!(!parent.is_null());

            // Group 1: r1 (WS_GROUP), checkbox, r2, r3
            let r1 = create_ctrl(
                ctx,
                b"Button",
                b"R1",
                WS_CHILD | WS_VISIBLE | WS_GROUP | BS_AUTORADIOBUTTON,
                parent,
                101,
            );
            let cb = create_ctrl(
                ctx,
                b"Button",
                b"CB",
                WS_CHILD | WS_VISIBLE | BS_AUTOCHECKBOX,
                parent,
                102,
            );
            let r2 = create_ctrl(
                ctx,
                b"Button",
                b"R2",
                WS_CHILD | WS_VISIBLE | BS_AUTORADIOBUTTON,
                parent,
                103,
            );
            let r3 = create_ctrl(
                ctx,
                b"Button",
                b"R3",
                WS_CHILD | WS_VISIBLE | BS_AUTORADIOBUTTON,
                parent,
                104,
            );

            // Group 2: g2_r1 (WS_GROUP), g2_r2
            let g2_r1 = create_ctrl(
                ctx,
                b"Button",
                b"G2R1",
                WS_CHILD | WS_VISIBLE | WS_GROUP | BS_AUTORADIOBUTTON,
                parent,
                201,
            );
            let g2_r2 = create_ctrl(
                ctx,
                b"Button",
                b"G2R2",
                WS_CHILD | WS_VISIBLE | BS_AUTORADIOBUTTON,
                parent,
                202,
            );

            // Check checkbox and group 2's first radio via BM_SETCHECK.
            SendMessageA(ctx, cb, BM_SETCHECK, BST_CHECKED, 0);
            SendMessageA(ctx, g2_r1, BM_SETCHECK, BST_CHECKED, 0);

            // Direct BM_SETCHECK on r1 and r2 leaves both checked (Wine msg.c:7620-7646).
            SendMessageA(ctx, r1, BM_SETCHECK, BST_CHECKED, 0);
            SendMessageA(ctx, r2, BM_SETCHECK, BST_CHECKED, 0);
            assert_eq!(SendMessageA(ctx, r1, BM_GETCHECK, 0, 0), BST_CHECKED);
            assert_eq!(SendMessageA(ctx, r2, BM_GETCHECK, 0, 0), BST_CHECKED);

            // Clicking r2 via BM_CLICK unchecks r1 and r3, keeps r2, cb, and g2_r1 checked.
            SendMessageA(ctx, r2, BM_CLICK, 0, 0);
            assert_eq!(SendMessageA(ctx, r1, BM_GETCHECK, 0, 0), BST_UNCHECKED);
            assert_eq!(SendMessageA(ctx, r2, BM_GETCHECK, 0, 0), BST_CHECKED);
            assert_eq!(SendMessageA(ctx, r3, BM_GETCHECK, 0, 0), BST_UNCHECKED);
            assert_eq!(SendMessageA(ctx, cb, BM_GETCHECK, 0, 0), BST_CHECKED);
            assert_eq!(SendMessageA(ctx, g2_r1, BM_GETCHECK, 0, 0), BST_CHECKED);
            assert_eq!(SendMessageA(ctx, g2_r2, BM_GETCHECK, 0, 0), BST_UNCHECKED);

            // Spacebar click on r3 unchecks r2 and checks r3.
            SendMessageA(ctx, r3, WM_KEYDOWN, VK_SPACE, 0);
            SendMessageA(ctx, r3, WM_KEYUP, VK_SPACE, 0);
            assert_eq!(SendMessageA(ctx, r1, BM_GETCHECK, 0, 0), BST_UNCHECKED);
            assert_eq!(SendMessageA(ctx, r2, BM_GETCHECK, 0, 0), BST_UNCHECKED);
            assert_eq!(SendMessageA(ctx, r3, BM_GETCHECK, 0, 0), BST_CHECKED);
            assert_eq!(SendMessageA(ctx, g2_r1, BM_GETCHECK, 0, 0), BST_CHECKED);

            // Clicking g2_r2 unchecks g2_r1 without affecting group 1.
            SendMessageA(ctx, g2_r2, BM_CLICK, 0, 0);
            assert_eq!(SendMessageA(ctx, g2_r1, BM_GETCHECK, 0, 0), BST_UNCHECKED);
            assert_eq!(SendMessageA(ctx, g2_r2, BM_GETCHECK, 0, 0), BST_CHECKED);
            assert_eq!(SendMessageA(ctx, r3, BM_GETCHECK, 0, 0), BST_CHECKED);

            DestroyWindow(ctx, parent);
        },
    );
}

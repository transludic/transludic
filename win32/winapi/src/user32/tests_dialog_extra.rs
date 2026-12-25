//! Unit tests for CreateDialogIndirectParamW and GetNextDlgGroupItem.

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_VISIBLE: u32 = 0x1000_0000;
const WS_DISABLED: u32 = 0x0800_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_GROUP: u32 = 0x0002_0000;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
}

fn write_cstr(ctx: &mut runtime::Context, at: u32, s: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, at, s);
    ctx.memory.write::<u8>(at + s.len() as u32, 0);
}

#[test]
fn next_dlg_group_item_cycles_within_ws_group() {
    in_own_process(
        concat!(
            module_path!(),
            "::next_dlg_group_item_cycles_within_ws_group"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            write_cstr(ctx, 0x1_0000, b"#32770");
            write_cstr(ctx, 0x1_0020, b"button");
            let dlg = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_0000),
                Ptr::new(0),
                WS_POPUP | WS_VISIBLE,
                0,
                0,
                CW::from_abi(200),
                CW::from_abi(100),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            let make_child = |ctx: &mut runtime::Context, style: u32, id: u32| {
                CreateWindowExA(
                    ctx,
                    0,
                    Ptr::new(0x1_0020),
                    Ptr::new(0),
                    WS_CHILD | WS_VISIBLE | style,
                    0,
                    0,
                    CW::from_abi(40),
                    CW::from_abi(20),
                    dlg,
                    id,
                    0x40_0000,
                    Ptr::new(0),
                )
            };
            let g1_a = make_child(ctx, WS_GROUP, 1);
            let g1_disabled = make_child(ctx, WS_DISABLED, 2);
            let g1_b = make_child(ctx, 0, 3);
            let g2_a = make_child(ctx, WS_GROUP, 4);

            // NULL + previous fails; NULL + forward returns first visible enabled child.
            assert!(GetNextDlgGroupItem(ctx, dlg, HWND::null(), true).is_null());
            assert_eq!(GetNextDlgGroupItem(ctx, dlg, HWND::null(), false), g1_a);
            assert_eq!(GetNextDlgGroupItem(ctx, dlg, dlg, false), g1_a);

            // Forward skips disabled item and wraps within group 1 (never enters g2_a).
            assert_eq!(GetNextDlgGroupItem(ctx, dlg, g1_a, false), g1_b);
            assert_eq!(GetNextDlgGroupItem(ctx, dlg, g1_b, false), g1_a);
            assert_eq!(GetNextDlgGroupItem(ctx, dlg, g1_disabled, false), g1_b);

            // Backward wraps within group 1.
            assert_eq!(GetNextDlgGroupItem(ctx, dlg, g1_a, true), g1_b);
            assert_eq!(GetNextDlgGroupItem(ctx, dlg, g1_b, true), g1_a);

            // Single-item group 2 wraps to itself.
            assert_eq!(GetNextDlgGroupItem(ctx, dlg, g2_a, false), g2_a);
            assert_eq!(GetNextDlgGroupItem(ctx, dlg, g2_a, true), g2_a);

            DestroyWindow(ctx, dlg);
        },
    );
}

#[test]
fn create_dialog_indirect_param_w_creates_unicode_dialog() {
    in_own_process(
        concat!(
            module_path!(),
            "::create_dialog_indirect_param_w_creates_unicode_dialog"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            // Minimal DLGTEMPLATE: style, exStyle, cdit=0, x, y, cx, cy, menu=0, class=0, title=0.
            let tmpl = 0x1_0200;
            let words: [u16; 12] = [
                (WS_POPUP & 0xffff) as u16,
                (WS_POPUP >> 16) as u16,
                0,
                0,
                0, // cdit
                0,
                0,
                100,
                60,
                0, // menu
                0, // class
                0, // title
            ];
            for (i, w) in words.iter().enumerate() {
                ctx.memory.write::<u16>(tmpl + (i as u32) * 2, *w);
            }
            let dlg =
                CreateDialogIndirectParamW(ctx, 0x40_0000, tmpl, HWND::null(), Ptr::new(0), 0);
            assert!(!dlg.is_null());
            assert!(IsWindowUnicode(ctx, dlg));
            DestroyWindow(ctx, dlg);
        },
    );
}

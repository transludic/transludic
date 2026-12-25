//! WS_EX_LAYOUTRTL DC layout and WS_CHILD inheritance (A2-08).

use crate::{
    FromABIParam, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WS_CHILD: u32 = 0x4000_0000;
const WS_POPUP: u32 = 0x8000_0000;
const WS_EX_NOINHERITLAYOUT: u32 = 0x0010_0000;
const WS_EX_LAYOUTRTL: u32 = 0x0040_0000;
const GWL_EXSTYLE: i32 = -20;
const LAYOUT_RTL: u32 = 1;

#[test]
fn layout_rtl_dc_and_child_inheritance() {
    in_own_process(
        concat!(module_path!(), "::layout_rtl_dc_and_child_inheritance"),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let ctx = &mut ctx;

            let cls = 0x1_0000;
            crate::guest::write_bytes(&mut ctx.memory, cls, b"Static\0");

            // Parent with WS_EX_LAYOUTRTL: its DC has LAYOUT_RTL and its child inherits it.
            let parent = CreateWindowExA(
                ctx,
                WS_EX_LAYOUTRTL,
                Ptr::new(cls),
                Ptr::new(0),
                WS_POPUP,
                0,
                0,
                CW::from_abi(100),
                CW::from_abi(100),
                HWND::null(),
                0,
                0,
                Ptr::new(0),
            );
            assert!(!parent.is_null());
            let dc = GetDC(ctx, parent);
            assert_eq!(crate::gdi32::GetLayout(ctx, dc), LAYOUT_RTL);
            assert_eq!(ReleaseDC(ctx, parent, dc), 1);

            let child = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls),
                Ptr::new(0),
                WS_CHILD,
                0,
                0,
                CW::from_abi(50),
                CW::from_abi(50),
                parent,
                1,
                0,
                Ptr::new(0),
            );
            assert_ne!(GetWindowLongA(ctx, child, GWL_EXSTYLE) & WS_EX_LAYOUTRTL, 0);
            let cdc = GetDC(ctx, child);
            assert_eq!(crate::gdi32::GetLayout(ctx, cdc), LAYOUT_RTL);
            assert_eq!(ReleaseDC(ctx, child, cdc), 1);

            // Parent with WS_EX_NOINHERITLAYOUT does NOT propagate WS_EX_LAYOUTRTL to children.
            let no_inh = CreateWindowExA(
                ctx,
                WS_EX_LAYOUTRTL | WS_EX_NOINHERITLAYOUT,
                Ptr::new(cls),
                Ptr::new(0),
                WS_POPUP,
                0,
                0,
                CW::from_abi(100),
                CW::from_abi(100),
                HWND::null(),
                0,
                0,
                Ptr::new(0),
            );
            let child2 = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls),
                Ptr::new(0),
                WS_CHILD,
                0,
                0,
                CW::from_abi(50),
                CW::from_abi(50),
                no_inh,
                2,
                0,
                Ptr::new(0),
            );
            assert_eq!(
                GetWindowLongA(ctx, child2, GWL_EXSTYLE) & WS_EX_LAYOUTRTL,
                0
            );
            let cdc2 = GetDC(ctx, child2);
            assert_eq!(crate::gdi32::GetLayout(ctx, cdc2), 0);
            assert_eq!(ReleaseDC(ctx, child2, cdc2), 1);
        },
    );
}

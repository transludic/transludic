//! Quick missing exports (A2-23, A2-24, A2-27, A2-28): GetDialogBaseUnits,
//! SetDoubleClickTime, SwapMouseButton, EnableScrollBar, GetScrollRange, SetCaretPos/GetCaretPos.

use crate::{
    FromABIParam, POINT, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

#[test]
fn dialog_base_units_double_click_swap_caret_and_scroll() {
    in_own_process(
        concat!(
            module_path!(),
            "::dialog_base_units_double_click_swap_caret_and_scroll"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let ctx = &mut ctx;

            // GetDialogBaseUnits: MAKELONG(8, 16)
            assert_eq!(GetDialogBaseUnits(ctx), (16 << 16) | 8);

            // SetDoubleClickTime / GetDoubleClickTime
            assert_eq!(GetDoubleClickTime(ctx), 500);
            assert!(SetDoubleClickTime(ctx, 250));
            assert_eq!(GetDoubleClickTime(ctx), 250);
            assert!(SetDoubleClickTime(ctx, 9999));
            assert_eq!(GetDoubleClickTime(ctx), 5000);
            assert!(SetDoubleClickTime(ctx, 0));
            assert_eq!(GetDoubleClickTime(ctx), 500);

            // SwapMouseButton returns previous state
            assert!(!SwapMouseButton(ctx, true));
            assert!(SwapMouseButton(ctx, false));
            assert!(!SwapMouseButton(ctx, false));

            // SetCaretPos / GetCaretPos
            assert!(SetCaretPos(ctx, 12, 34));
            assert!(GetCaretPos(ctx, Ptr::new(0x1_0400)));
            let pt = Ptr::<POINT>::new(0x1_0400).read(&ctx.memory).unwrap();
            assert_eq!((pt.x, pt.y), (12, 34));
            assert!(!GetCaretPos(ctx, Ptr::new(0)));

            // GetScrollRange / EnableScrollBar
            let cls = 0x1_0000;
            crate::guest::write_bytes(&mut ctx.memory, cls, b"ScrollBar\0");
            let sb = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls),
                Ptr::new(0),
                0x8000_0000,
                0,
                0,
                CW::from_abi(100),
                CW::from_abi(20),
                HWND::null(),
                0,
                0,
                Ptr::new(0),
            );
            assert!(!sb.is_null());
            assert!(SetScrollRange(ctx, sb, 2, 10, 90, false));
            assert!(GetScrollRange(
                ctx,
                sb,
                2,
                Ptr::new(0x1_0500),
                Ptr::new(0x1_0504)
            ));
            assert_eq!(ctx.memory.read::<i32>(0x1_0500), 10);
            assert_eq!(ctx.memory.read::<i32>(0x1_0504), 90);

            assert!(EnableScrollBar(ctx, sb, 2, 3)); // ESB_DISABLE_BOTH
            assert!(!IsWindowEnabled(ctx, sb));
            assert!(EnableScrollBar(ctx, sb, 2, 0)); // ESB_ENABLE_BOTH
            assert!(IsWindowEnabled(ctx, sb));

            // Non-scrollbar window rejects SB_CTL with ERROR_INVALID_PARAMETER.
            let scls = 0x1_0100;
            crate::guest::write_bytes(&mut ctx.memory, scls, b"Static\0");
            let w = CreateWindowExA(
                ctx,
                0,
                Ptr::new(scls),
                Ptr::new(0),
                0x8000_0000,
                0,
                0,
                CW::from_abi(50),
                CW::from_abi(50),
                HWND::null(),
                0,
                0,
                Ptr::new(0),
            );
            assert!(!EnableScrollBar(ctx, w, 2, 0));
            assert_eq!(crate::kernel32::last_error(), 87);
        },
    );
}

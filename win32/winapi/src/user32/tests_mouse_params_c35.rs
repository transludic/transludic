//! Regression test for C35: SwapMouseButton / SPI_SETMOUSEBUTTONSWAP swaps left/right mouse
//! button messages and MK_LBUTTON/MK_RBUTTON, and SetDoubleClickTime / SPI_SETDOUBLECLICKTIME
//! logs a faked! line noting WM_*BUTTONDBLCLK synthesis isn't implemented yet.

use crate::{
    Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WM_LBUTTONDOWN: u32 = 0x0201;
const WM_LBUTTONUP: u32 = 0x0202;
const WM_RBUTTONDOWN: u32 = 0x0204;
const MK_LBUTTON: u32 = 0x0001;
const MK_RBUTTON: u32 = 0x0002;
const PM_REMOVE: u32 = 1;

#[test]
fn swap_mouse_button_swaps_messages_and_double_click_logs_faked() {
    in_own_process(
        concat!(
            module_path!(),
            "::swap_mouse_button_swaps_messages_and_double_click_logs_faked"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let ctx = &mut ctx;
            super::dialog_canvas::ensure_canvas();

            let msg_addr = 0x1_0000;
            let mk_mouse =
                |button: host::MouseButton, buttons: host::MouseButton| host::MouseMessage {
                    x: 10,
                    y: 20,
                    button,
                    buttons,
                    time: Some(100),
                };

            // Default (unswapped): Left down -> WM_LBUTTONDOWN + MK_LBUTTON.
            state()
                .message_queue
                .borrow_mut()
                .enqueue_message(host::Message::MouseDown(mk_mouse(
                    host::MouseButton::Left,
                    host::MouseButton::Left,
                )));
            assert!(PeekMessageA(
                ctx,
                Ptr::new(msg_addr),
                HWND::null(),
                0,
                0,
                PM_REMOVE
            ));
            assert_eq!(ctx.memory.read::<u32>(msg_addr + 4), WM_LBUTTONDOWN);
            assert_eq!(
                ctx.memory.read::<u32>(msg_addr + 8) & MK_LBUTTON,
                MK_LBUTTON
            );

            // SwapMouseButton(TRUE): Left down -> WM_RBUTTONDOWN + MK_RBUTTON;
            // Right up -> WM_LBUTTONUP.
            assert!(!SwapMouseButton(ctx, true));
            state()
                .message_queue
                .borrow_mut()
                .enqueue_message(host::Message::MouseDown(mk_mouse(
                    host::MouseButton::Left,
                    host::MouseButton::Left,
                )));
            assert!(PeekMessageA(
                ctx,
                Ptr::new(msg_addr),
                HWND::null(),
                0,
                0,
                PM_REMOVE
            ));
            assert_eq!(
                ctx.memory.read::<u32>(msg_addr + 4),
                WM_RBUTTONDOWN,
                "SwapMouseButton(TRUE) must translate physical Left down to WM_RBUTTONDOWN"
            );
            assert_eq!(
                ctx.memory.read::<u32>(msg_addr + 8) & (MK_LBUTTON | MK_RBUTTON),
                MK_RBUTTON,
                "SwapMouseButton(TRUE) must swap MK_LBUTTON/MK_RBUTTON in wParam"
            );

            state()
                .message_queue
                .borrow_mut()
                .enqueue_message(host::Message::MouseUp(mk_mouse(
                    host::MouseButton::Right,
                    host::MouseButton::empty(),
                )));
            assert!(PeekMessageA(
                ctx,
                Ptr::new(msg_addr),
                HWND::null(),
                0,
                0,
                PM_REMOVE
            ));
            assert_eq!(
                ctx.memory.read::<u32>(msg_addr + 4),
                WM_LBUTTONUP,
                "SwapMouseButton(TRUE) must translate physical Right up to WM_LBUTTONUP"
            );

            // Restore normal buttons.
            assert!(SwapMouseButton(ctx, false));

            // SetDoubleClickTime must log a faked! site since WM_*BUTTONDBLCLK isn't synthesized.
            assert!(SetDoubleClickTime(ctx, 250));
            assert_eq!(GetDoubleClickTime(ctx), 250);
            let logged = crate::faked::snapshot().iter().any(|(_, area, what, n)| {
                *area == "user32" && what.contains("DoubleClickTime") && *n > 0
            });
            assert!(
                logged,
                "SetDoubleClickTime must log a faked! line when double-click synthesis isn't implemented"
            );
        },
    );
}

use crate::{
    HANDLE, Ptr, RECT, gdi32,
    test_util::{context_of, in_own_process},
    user32::{
        CreateWindowExA, DestroyWindow, FlashWindow, HWND, InvertRect, ShowWindow, WaitForInputIdle,
    },
};

#[test]
fn flash_window_invert_rect_and_wait_for_input_idle() {
    in_own_process(
        concat!(
            module_path!(),
            "::flash_window_invert_rect_and_wait_for_input_idle"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;

            // FlashWindow: invalid HWND returns 0 with ERROR_INVALID_PARAMETER (87).
            assert_eq!(FlashWindow(ctx, HWND::null(), true), 0);
            assert_eq!(crate::kernel32::last_error(), 87);

            crate::guest::write_bytes(&mut ctx.memory, 0x1_8000, b"static\0");
            let w = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_8000),
                Ptr::new(0),
                0x10cf_0000,
                0,
                0,
                crate::FromABIParam::from_abi(100),
                crate::FromABIParam::from_abi(80),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!w.is_null());
            ShowWindow(ctx, w, 5);
            // Active shown window: FlashWindow returns 1 (was active) and minimized also returns 1.
            assert_eq!(FlashWindow(ctx, w, true), 1);
            ShowWindow(ctx, w, 6); // SW_MINIMIZE
            assert_eq!(FlashWindow(ctx, w, false), 1);
            DestroyWindow(ctx, w);

            // InvertRect: inverts pixels inside rect and leaves outside pixels untouched.
            let bmp = gdi32::new_bitmap(ctx, 16, 16);
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let old = gdi32::SelectObject(ctx, dc, bmp);
            gdi32::SetPixel(ctx, dc, 2, 2, gdi32::COLORREF::from_rgb(0x10, 0x20, 0x30));
            gdi32::SetPixel(ctx, dc, 10, 10, gdi32::COLORREF::from_rgb(0x10, 0x20, 0x30));

            let rc_addr = 0x1_8100;
            ctx.memory.write(
                rc_addr,
                RECT {
                    left: 1,
                    top: 1,
                    right: 5,
                    bottom: 5,
                },
            );
            assert!(!InvertRect(ctx, dc, Ptr::new(0)));
            assert!(InvertRect(ctx, dc, Ptr::new(rc_addr)));
            assert_eq!(
                gdi32::GetPixel(ctx, dc, 2, 2),
                gdi32::COLORREF::from_rgb(0xef, 0xdf, 0xcf).as_win32()
            );
            assert_eq!(
                gdi32::GetPixel(ctx, dc, 10, 10),
                gdi32::COLORREF::from_rgb(0x10, 0x20, 0x30).as_win32()
            );
            // Inverting twice restores the original pixel.
            assert!(InvertRect(ctx, dc, Ptr::new(rc_addr)));
            assert_eq!(
                gdi32::GetPixel(ctx, dc, 2, 2),
                gdi32::COLORREF::from_rgb(0x10, 0x20, 0x30).as_win32()
            );
            gdi32::SelectObject(ctx, dc, old);
            gdi32::DeleteDC(ctx, dc);
            gdi32::DeleteObject(ctx, bmp);

            // WaitForInputIdle: invalid handle fails (WAIT_FAILED); current process succeeds (0).
            assert_eq!(WaitForInputIdle(ctx, HANDLE::null(), 100), 0xffff_ffff);
            assert_eq!(
                WaitForInputIdle(ctx, HANDLE::from_raw(0x1234), 100),
                0xffff_ffff
            );
            assert_eq!(WaitForInputIdle(ctx, HANDLE::from_raw(0xffff_ffff), 100), 0);
        },
    );
}

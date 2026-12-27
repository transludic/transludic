use crate::gdi32::{
    CreateBitmap, CreateCompatibleDC, CreateRectRgn, CreateSolidBrush, DeleteDC, DeleteObject,
    GetBkColor, GetPixel, GetRgnBox, GetTextColor, SelectObject, SetBkColor, SetPixel,
    SetTextColor,
};
use crate::test_util::in_own_process;
use crate::user32::{
    CreateIconIndirect, CreateWindowExA, DestroyIcon, DestroyWindow, DrawIconEx, GetUpdateRect,
    GetWindowRgn, HWND, InvalidateRgn, LoadIconA, PlaySoundEvent, SetWindowRgn, ShowWindow,
    ValidateRgn,
};
use crate::{Ptr, RECT};

fn make_window(ctx: &mut runtime::Context) -> HWND {
    crate::guest::write_bytes(&mut ctx.memory, 0x1_8000, b"static\0");
    let w = CreateWindowExA(
        ctx,
        0,
        Ptr::new(0x1_8000),
        Ptr::new(0),
        0x9000_0000, // WS_POPUP | WS_VISIBLE
        0,
        0,
        crate::FromABIParam::from_abi(100),
        crate::FromABIParam::from_abi(80),
        HWND::null(),
        0,
        0x40_0000,
        Ptr::new(0),
    );
    ShowWindow(ctx, w, 5); // SW_SHOW
    w
}

#[test]
fn set_and_get_window_rgn_and_cleanup() {
    in_own_process(
        concat!(module_path!(), "::set_and_get_window_rgn_and_cleanup"),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;

            let w = make_window(ctx);
            assert!(!w.is_null());

            // Invalid window fails with ERROR_INVALID_WINDOW_HANDLE (1400).
            assert_eq!(SetWindowRgn(ctx, HWND::from_raw(0x7777), 0, false), 0);
            assert_eq!(crate::kernel32::last_error(), 1400);

            // Setting a valid region succeeds and takes ownership of the handle.
            let rgn = CreateRectRgn(ctx, 10, 20, 60, 50);
            assert!(!rgn.is_null());
            assert_eq!(SetWindowRgn(ctx, w, rgn.to_raw(), true), 1);

            // GetWindowRgn copies the stored region and returns SIMPLEREGION (2).
            let out = CreateRectRgn(ctx, 0, 0, 0, 0);
            assert_eq!(GetWindowRgn(ctx, w, out.to_raw()), 2);
            let rc_addr = 0x1_9000;
            assert_eq!(GetRgnBox(ctx, out, Ptr::new(rc_addr)), 2);
            let rc = Ptr::<RECT>::new(rc_addr).read(&ctx.memory).unwrap();
            assert_eq!(
                rc,
                RECT {
                    left: 10,
                    top: 20,
                    right: 60,
                    bottom: 50,
                }
            );

            // Clearing with NULL removes the region so GetWindowRgn returns ERROR (0).
            assert_eq!(SetWindowRgn(ctx, w, 0, false), 1);
            assert_eq!(GetWindowRgn(ctx, w, out.to_raw()), 0);

            // Setting a region then destroying the window clears its stored region cleanly.
            let rgn2 = CreateRectRgn(ctx, 1, 2, 3, 4);
            assert_eq!(SetWindowRgn(ctx, w, rgn2.to_raw(), false), 1);
            assert!(DestroyWindow(ctx, w));
            assert_eq!(GetWindowRgn(ctx, w, out.to_raw()), 0);
            assert_eq!(crate::kernel32::last_error(), 1400);
            DeleteObject(ctx, out);
        },
    );
}

#[test]
fn invalidate_and_validate_rgn() {
    in_own_process(
        concat!(module_path!(), "::invalidate_and_validate_rgn"),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;

            let w = make_window(ctx);
            assert!(!w.is_null());

            // NULL hwnd fails with ERROR_INVALID_WINDOW_HANDLE (1400).
            assert!(!InvalidateRgn(ctx, HWND::null(), 0, false));
            assert_eq!(crate::kernel32::last_error(), 1400);
            assert!(!ValidateRgn(ctx, HWND::null(), 0));
            assert_eq!(crate::kernel32::last_error(), 1400);

            // Validate whole window first so update rect is empty.
            assert!(ValidateRgn(ctx, w, 0));
            let rc_addr = 0x1_9000;
            assert!(!GetUpdateRect(ctx, w, Ptr::new(rc_addr), false));

            // Invalidate a specific sub-region.
            let r1 = CreateRectRgn(ctx, 10, 10, 40, 30);
            assert!(InvalidateRgn(ctx, w, r1.to_raw(), true));
            assert!(GetUpdateRect(ctx, w, Ptr::new(rc_addr), false));
            let rc = Ptr::<RECT>::new(rc_addr).read(&ctx.memory).unwrap();
            assert_eq!(
                rc,
                RECT {
                    left: 10,
                    top: 10,
                    right: 40,
                    bottom: 30,
                }
            );

            // Validate top band (10..20): remaining update rect shrinks to (20..30).
            let r2 = CreateRectRgn(ctx, 10, 10, 40, 20);
            assert!(ValidateRgn(ctx, w, r2.to_raw()));
            assert!(GetUpdateRect(ctx, w, Ptr::new(rc_addr), false));
            let rc = Ptr::<RECT>::new(rc_addr).read(&ctx.memory).unwrap();
            assert_eq!(
                rc,
                RECT {
                    left: 10,
                    top: 20,
                    right: 40,
                    bottom: 30,
                }
            );

            // Validate rest clears update rect.
            assert!(ValidateRgn(ctx, w, 0));
            assert!(!GetUpdateRect(ctx, w, Ptr::new(rc_addr), false));

            DeleteObject(ctx, r1);
            DeleteObject(ctx, r2);
        },
    );
}

#[test]
fn draw_icon_ex_and_play_sound_event() {
    in_own_process(
        concat!(module_path!(), "::draw_icon_ex_and_play_sound_event"),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;

            let dc = CreateCompatibleDC(ctx, crate::gdi32::HDC::null());
            let dst_bmp = CreateBitmap(ctx, 16, 16, 1, 32, 0);
            let prev = SelectObject(ctx, dc, dst_bmp);

            // Invalid icon handle fails with ERROR_INVALID_CURSOR_HANDLE (1402).
            assert!(!DrawIconEx(ctx, dc, 0, 0, 0xdead, 16, 16, 0, 0, 3));
            assert_eq!(crate::kernel32::last_error(), 1402);

            // Stand-in icon succeeds and honors background brush fill.
            let standin = LoadIconA(ctx, 0, Ptr::new(32512));
            let brush = CreateSolidBrush(ctx, crate::FromABIParam::from_abi(0x0011_2233));
            assert!(DrawIconEx(
                ctx,
                dc,
                0,
                0,
                standin,
                8,
                8,
                0,
                brush.to_raw(),
                3,
            ));
            assert_eq!(GetPixel(ctx, dc, 2, 2), 0x0011_2233);

            // Real icon via CreateIconIndirect draws masked/color pixels accurately even with
            // non-default DC TextColor/BkColor, and restores both DC colors afterwards.
            let mask_bits_addr = 0x1_9080;
            // 4x4 1-bpp monochrome mask (2 bytes per row): x=0 is 0 (opaque), x=1..3 are 1 (transparent).
            let mask_bits: [u8; 8] = [0x70, 0x00, 0x70, 0x00, 0x70, 0x00, 0x70, 0x00];
            crate::guest::write_bytes(&mut ctx.memory, mask_bits_addr, &mask_bits);
            let mask = CreateBitmap(ctx, 4, 4, 1, 1, mask_bits_addr);
            let color = CreateBitmap(ctx, 4, 4, 1, 32, 0);
            let color_dc = CreateCompatibleDC(ctx, crate::gdi32::HDC::null());
            let prev_c = SelectObject(ctx, color_dc, color);
            SetPixel(
                ctx,
                color_dc,
                0,
                0,
                crate::FromABIParam::from_abi(0x0033_6699),
            );
            SetPixel(
                ctx,
                color_dc,
                1,
                0,
                crate::FromABIParam::from_abi(0x0000_0000),
            );
            SelectObject(ctx, color_dc, prev_c);
            DeleteDC(ctx, color_dc);

            let info_addr = 0x1_9100;
            ctx.memory.write::<u32>(info_addr, 1); // fIcon = TRUE
            ctx.memory.write::<u32>(info_addr + 4, 0);
            ctx.memory.write::<u32>(info_addr + 8, 0);
            ctx.memory.write::<u32>(info_addr + 12, mask.to_raw());
            ctx.memory.write::<u32>(info_addr + 16, color.to_raw());
            let icon = CreateIconIndirect(ctx, info_addr);
            assert_ne!(icon, 0);

            // Paint a known background and set non-default TextColor/BkColor on the target DC.
            SetPixel(ctx, dc, 0, 0, crate::FromABIParam::from_abi(0x00ee_ddcc));
            SetPixel(ctx, dc, 1, 0, crate::FromABIParam::from_abi(0x00ee_ddcc));
            SetTextColor(ctx, dc, 0x0012_3456);
            SetBkColor(ctx, dc, 0x00ab_cdef);

            assert!(DrawIconEx(ctx, dc, 0, 0, icon, 4, 4, 0, 0, 3));
            // Opaque pixel (mask bit 0) takes color bitmap pixel; transparent pixel (mask bit 1)
            // preserves background. Both fail if TextColor/BkColor weren't temporarily set to 0/white.
            assert_eq!(GetPixel(ctx, dc, 0, 0), 0x0033_6699);
            assert_eq!(GetPixel(ctx, dc, 1, 0), 0x00ee_ddcc);
            assert_eq!(GetTextColor(ctx, dc), 0x0012_3456);
            assert_eq!(GetBkColor(ctx, dc), 0x00ab_cdef);
            assert_ne!(DestroyIcon(ctx, icon), 0);

            // PlaySoundEvent returns TRUE cleanly.
            assert!(PlaySoundEvent(ctx, 0));

            SelectObject(ctx, dc, prev);
            DeleteObject(ctx, mask);
            DeleteObject(ctx, color);
            DeleteObject(ctx, brush);
            DeleteObject(ctx, dst_bmp);
            DeleteDC(ctx, dc);
        },
    );
}

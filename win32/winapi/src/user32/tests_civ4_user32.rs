use crate::gdi32::{
    CreateBitmap, CreateCompatibleDC, CreateSolidBrush, DeleteDC, DeleteObject, GetPixel,
    SelectObject,
};
use crate::test_util::in_own_process;
use crate::user32::{
    AnimateWindow, CharNextW, CharUpperW, CheckRadioButton, CreateWindowExA, CreateWindowExW,
    DestroyWindow, FindWindowW, FrameRect, GetWindowContextHelpId, GrayStringW, HWND,
    IsDialogMessageW, IsWindowVisible, LoadAcceleratorsW, MapDialogRect, SendMessageA,
    SetWindowContextHelpId, TranslateMDISysAccel,
};
use crate::{Ptr, RECT};

fn write_u16s(mem: &mut runtime::Memory, addr: u32, s: &str) {
    let units: Vec<u16> = s.encode_utf16().chain(std::iter::once(0)).collect();
    for (i, u) in units.iter().enumerate() {
        assert!(crate::guest::write_bytes(
            mem,
            addr + (i as u32) * 2,
            &u.to_le_bytes()
        ));
    }
}

#[test]
fn char_upper_w_next_w_and_load_accelerators_w() {
    in_own_process(
        concat!(
            module_path!(),
            "::char_upper_w_next_w_and_load_accelerators_w"
        ),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            let ctx = &mut ctx;

            // Single code unit CharUpperW.
            assert_eq!(CharUpperW(ctx, b'a' as u32), b'A' as u32);
            assert_eq!(CharUpperW(ctx, b'Z' as u32), b'Z' as u32);

            // In-place UTF-16 string CharUpperW + CharNextW.
            let s = 0x1_8000;
            write_u16s(&mut ctx.memory, s, "aB!");
            assert_eq!(CharUpperW(ctx, s), s);
            assert_eq!(ctx.memory.read::<u16>(s), b'A' as u16);
            assert_eq!(ctx.memory.read::<u16>(s + 2), b'B' as u16);
            assert_eq!(ctx.memory.read::<u16>(s + 4), b'!' as u16);

            assert_eq!(CharNextW(ctx, s), s + 2);
            assert_eq!(CharNextW(ctx, s + 4), s + 6);
            // At NUL terminator, CharNextW stays put.
            assert_eq!(CharNextW(ctx, s + 6), s + 6);

            // LoadAcceleratorsW on module without resource directory returns 0 + 1812.
            assert_eq!(LoadAcceleratorsW(ctx, 0, Ptr::new(1)), 0);
            assert_eq!(crate::kernel32::last_error(), 1812);
        },
    );
}

#[test]
fn find_window_w_context_help_id_and_animate_window() {
    in_own_process(
        concat!(
            module_path!(),
            "::find_window_w_context_help_id_and_animate_window"
        ),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;

            let cls = 0x1_8000;
            let title = 0x1_8100;
            write_u16s(&mut ctx.memory, cls, "static");
            write_u16s(&mut ctx.memory, title, "FearWindow");
            let w = CreateWindowExW(
                ctx,
                0,
                Ptr::new(cls),
                Ptr::new(title),
                0x8000_0000, // WS_POPUP (hidden initially)
                0,
                0,
                crate::FromABIParam::from_abi(64),
                crate::FromABIParam::from_abi(48),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            assert!(!w.is_null());

            // FindWindowW finds our window by class & title.
            assert_eq!(FindWindowW(ctx, cls, title), w);
            assert_eq!(FindWindowW(ctx, 0, title), w);

            // ContextHelpId round-trip and invalid/desktop rejection.
            assert_eq!(GetWindowContextHelpId(ctx, w), 0);
            assert!(SetWindowContextHelpId(ctx, w, 0x1234));
            assert_eq!(GetWindowContextHelpId(ctx, w), 0x1234);
            assert!(!SetWindowContextHelpId(ctx, HWND::from_raw(0x7777), 1));

            // AnimateWindow: hidden -> hide fails; hidden -> show succeeds; shown -> hide succeeds.
            assert!(!IsWindowVisible(ctx, w));
            assert!(!AnimateWindow(ctx, w, 100, 0x0001_0000)); // AW_HIDE on already hidden
            assert_eq!(crate::kernel32::last_error(), 87);
            assert!(AnimateWindow(ctx, w, 100, 0x0002_0000)); // AW_ACTIVATE
            assert!(IsWindowVisible(ctx, w));
            assert!(AnimateWindow(ctx, w, 100, 0x0001_0000)); // AW_HIDE
            assert!(!IsWindowVisible(ctx, w));

            assert!(DestroyWindow(ctx, w));
            assert_eq!(GetWindowContextHelpId(ctx, w), 0);
        },
    );
}

#[test]
fn frame_rect_and_gray_string_w() {
    in_own_process(
        concat!(module_path!(), "::frame_rect_and_gray_string_w"),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;

            let dc = CreateCompatibleDC(ctx, crate::gdi32::HDC::null());
            let bmp = CreateBitmap(ctx, 16, 16, 1, 32, 0);
            let prev = SelectObject(ctx, dc, bmp);
            let brush = CreateSolidBrush(ctx, crate::FromABIParam::from_abi(0x0000_ff00));

            let rc_addr = 0x1_8200;
            Ptr::<RECT>::new(rc_addr).write(
                &mut ctx.memory,
                RECT {
                    left: 2,
                    top: 2,
                    right: 10,
                    bottom: 10,
                },
            );
            assert_eq!(FrameRect(ctx, dc, Ptr::new(rc_addr), brush.to_raw()), 1);
            // Border pixels are green, interior pixel remains black (0).
            assert_eq!(GetPixel(ctx, dc, 2, 2), 0x0000_ff00);
            assert_eq!(GetPixel(ctx, dc, 9, 9), 0x0000_ff00);
            assert_eq!(GetPixel(ctx, dc, 5, 5), 0);

            // Empty rect returns 0.
            Ptr::<RECT>::new(rc_addr).write(&mut ctx.memory, RECT::default());
            assert_eq!(FrameRect(ctx, dc, Ptr::new(rc_addr), brush.to_raw()), 0);

            // GrayStringW with string and NULL callback succeeds; NULL DC returns false.
            let txt = 0x1_8300;
            write_u16s(&mut ctx.memory, txt, "Hi");
            assert!(GrayStringW(ctx, dc, brush.to_raw(), 0, txt, 0, 0, 0, 0, 0));
            assert!(!GrayStringW(
                ctx,
                crate::gdi32::HDC::null(),
                brush.to_raw(),
                0,
                txt,
                0,
                0,
                0,
                0,
                0,
            ));

            SelectObject(ctx, dc, prev);
            DeleteObject(ctx, brush);
            DeleteObject(ctx, bmp);
            DeleteDC(ctx, dc);
        },
    );
}

#[test]
fn dialog_radio_map_rect_is_dialog_msg_w_and_mdi_accel() {
    in_own_process(
        concat!(
            module_path!(),
            "::dialog_radio_map_rect_is_dialog_msg_w_and_mdi_accel"
        ),
        || {
            let mut ctx = crate::test_util::context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;

            crate::guest::write_bytes(&mut ctx.memory, 0x1_8000, b"static\0");
            crate::guest::write_bytes(&mut ctx.memory, 0x1_8020, b"button\0");
            let dlg = CreateWindowExA(
                ctx,
                0,
                Ptr::new(0x1_8000),
                Ptr::new(0),
                0x8000_0000,
                0,
                0,
                crate::FromABIParam::from_abi(200),
                crate::FromABIParam::from_abi(100),
                HWND::null(),
                0,
                0x40_0000,
                Ptr::new(0),
            );
            let mut btns = Vec::new();
            for id in 100u32..=102 {
                let b = CreateWindowExA(
                    ctx,
                    0,
                    Ptr::new(0x1_8020),
                    Ptr::new(0),
                    0x4000_0009, // WS_CHILD | BS_AUTORADIOBUTTON
                    0,
                    0,
                    crate::FromABIParam::from_abi(20),
                    crate::FromABIParam::from_abi(20),
                    dlg,
                    id,
                    0x40_0000,
                    Ptr::new(0),
                );
                btns.push(b);
            }

            // CheckRadioButton checks 101 and unchecks 100 & 102.
            assert!(CheckRadioButton(ctx, dlg, 100, 102, 101));
            const BM_GETCHECK: u32 = 0x00f0;
            assert_eq!(SendMessageA(ctx, btns[0], BM_GETCHECK, 0, 0), 0);
            assert_eq!(SendMessageA(ctx, btns[1], BM_GETCHECK, 0, 0), 1);
            assert_eq!(SendMessageA(ctx, btns[2], BM_GETCHECK, 0, 0), 0);

            // MapDialogRect: non-dialog fails; dialog with base units (6, 13) maps accurately.
            let rc_addr = 0x1_8400;
            Ptr::<RECT>::new(rc_addr).write(
                &mut ctx.memory,
                RECT {
                    left: 4,
                    top: 8,
                    right: 40,
                    bottom: 24,
                },
            );
            assert!(!MapDialogRect(ctx, dlg, Ptr::new(rc_addr)));
            crate::user32::dialog::init_info(dlg.to_raw(), None);
            crate::user32::dialog::set_base_units(dlg.to_raw(), 6, 13);
            assert!(MapDialogRect(ctx, dlg, Ptr::new(rc_addr)));
            let mapped = Ptr::<RECT>::new(rc_addr).read(&ctx.memory).unwrap();
            assert_eq!(
                mapped,
                RECT {
                    left: 6,
                    top: 13,
                    right: 60,
                    bottom: 39,
                }
            );

            // IsDialogMessageW returns false for a message targeting an unrelated window.
            let msg_addr = 0x1_8500;
            ctx.memory
                .write::<[u32; 7]>(msg_addr, [0, 0x0100, 0x41, 0, 0, 0, 0]);
            assert!(!IsDialogMessageW(ctx, dlg, Ptr::new(msg_addr)));
            // TranslateMDISysAccel returns false for non-MDI client window.
            assert!(!TranslateMDISysAccel(ctx, dlg, Ptr::new(msg_addr)));
        },
    );
}

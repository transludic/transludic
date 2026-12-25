//! Regression test for C14: WM_GETICON(ICON_SMALL2) only derives from the window's
//! ICON_BIG slot and returns 0 when neither ICON_SMALL nor ICON_BIG is set (never falling
//! back to class icons or fabricating a blank icon).

use crate::{
    FromABIParam, HANDLE, Ptr,
    test_util::{context_of, in_own_process},
    user32::*,
};

const WM_GETICON: u32 = 0x007f;
const WM_SETICON: u32 = 0x0080;
const ICON_SMALL: u32 = 0;
const ICON_BIG: u32 = 1;
const ICON_SMALL2: u32 = 2;

#[test]
fn wm_geticon_small2_only_uses_window_big_icon() {
    in_own_process(
        concat!(
            module_path!(),
            "::wm_geticon_small2_only_uses_window_big_icon"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let ctx = &mut ctx;

            let bits = 0x1_0100;
            ctx.memory.write::<[u8; 64]>(bits, [0; 64]);
            let cls_icon = CreateIcon(ctx, 0, 24, 24, 1, 1, bits, bits);
            let cls_icon_sm = CreateIcon(ctx, 0, 16, 16, 1, 1, bits, bits);
            let big_icon = CreateIcon(ctx, 0, 20, 20, 1, 1, bits, bits);
            assert!(cls_icon != 0 && cls_icon_sm != 0 && big_icon != 0);

            // 1. Window with no icons at all (Static class has no class icons).
            let static_name = 0x1_0000;
            crate::guest::write_bytes(&mut ctx.memory, static_name, b"Static\0");
            let hwnd_plain = CreateWindowExA(
                ctx,
                0,
                Ptr::new(static_name),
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
            assert!(!hwnd_plain.is_null());
            assert_eq!(SendMessageA(ctx, hwnd_plain, WM_GETICON, ICON_SMALL2, 0), 0);

            // 2. Window whose class has both hIcon and hIconSm, but window has no WM_SETICON.
            let cls_name = 0x1_0040;
            crate::guest::write_bytes(&mut ctx.memory, cls_name, b"C14IconClass\0");
            let wcx = 0x1_0200;
            let fields: [u32; 12] = [
                48, // cbSize
                0,  // style
                0,  // lpfnWndProc (not called directly; handled via DefWindowProc fallback)
                0,
                0,
                0,
                cls_icon,    // hIcon
                0,           // hCursor
                0,           // hbrBackground
                0,           // lpszMenuName
                cls_name,    // lpszClassName
                cls_icon_sm, // hIconSm
            ];
            for (i, v) in fields.iter().enumerate() {
                ctx.memory.write::<u32>(wcx + (i as u32) * 4, *v);
            }
            assert_ne!(RegisterClassExA(ctx, wcx), 0);
            let hwnd_cls = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls_name),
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
            assert!(!hwnd_cls.is_null());
            assert_eq!(
                DefWindowProcA(ctx, hwnd_cls, WM_GETICON.try_into(), ICON_SMALL2, 0),
                0,
                "WM_GETICON(ICON_SMALL2) must not fall back to class icon"
            );

            // 3. Setting ICON_BIG enables ICON_SMALL2; clearing ICON_BIG clears ICON_SMALL2.
            assert_eq!(
                DefWindowProcA(ctx, hwnd_cls, WM_SETICON.try_into(), ICON_BIG, big_icon),
                0
            );
            let sm2 = DefWindowProcA(ctx, hwnd_cls, WM_GETICON.try_into(), ICON_SMALL2, 0);
            assert_ne!(sm2, 0);
            assert_eq!(
                DefWindowProcA(ctx, hwnd_cls, WM_GETICON.try_into(), ICON_SMALL, 0),
                0
            );

            assert_eq!(
                DefWindowProcA(ctx, hwnd_cls, WM_SETICON.try_into(), ICON_BIG, 0),
                big_icon
            );
            assert_eq!(
                DefWindowProcA(ctx, hwnd_cls, WM_GETICON.try_into(), ICON_SMALL2, 0),
                0,
                "clearing ICON_BIG must also clear ICON_SMALL2"
            );

            assert_eq!(DestroyIcon(ctx, cls_icon), 1);
            assert_eq!(DestroyIcon(ctx, cls_icon_sm), 1);
            assert_eq!(DestroyIcon(ctx, big_icon), 1);
            let _ = HANDLE::null();
        },
    );
}

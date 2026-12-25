//! CreateIcon/CreateCursor bitmaps, WM_SETICON/WM_GETICON, and InternalGetWindowIcon (A2-04).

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

fn icon_size(ctx: &mut runtime::Context, h_icon: u32) -> (u32, u32) {
    let info = 0x1_0400;
    assert!(GetIconInfo(ctx, h_icon, info));
    let [_, _, _, hbm_mask, hbm_color]: [u32; 5] = ctx.memory.read(info);
    let target = if hbm_color != 0 { hbm_color } else { hbm_mask };
    let bm = 0x1_0440;
    assert_ne!(
        crate::gdi32::GetObjectA(ctx, HANDLE::from_raw(target), 24, bm),
        0
    );
    let w = ctx.memory.read::<u32>(bm + 4);
    let mut h = ctx.memory.read::<u32>(bm + 8);
    if hbm_color == 0 {
        h /= 2;
    }
    if hbm_mask != 0 {
        crate::gdi32::DeleteObject(ctx, HANDLE::from_raw(hbm_mask));
    }
    if hbm_color != 0 {
        crate::gdi32::DeleteObject(ctx, HANDLE::from_raw(hbm_color));
    }
    (w, h)
}

#[test]
fn create_icon_cursor_wm_seticon_and_internal_get_window_icon() {
    in_own_process(
        concat!(
            module_path!(),
            "::create_icon_cursor_wm_seticon_and_internal_get_window_icon"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
            ctx.cpu.regs.esp = 0x1f_0000;
            let ctx = &mut ctx;

            let bits = 0x1_0100;
            ctx.memory.write::<[u8; 64]>(bits, [0; 64]);

            // CreateIcon & CreateCursor produce real bitmaps readable by GetIconInfo.
            let icon10 = CreateIcon(ctx, 0, 10, 10, 1, 1, bits, bits);
            let icon20 = CreateIcon(ctx, 0, 20, 20, 1, 1, bits, bits);
            let cur = CreateCursor(ctx, 0, 3, 4, 16, 16, Ptr::new(bits), Ptr::new(bits));
            assert!(icon10 != 0 && icon20 != 0 && cur != 0);
            assert_eq!(icon_size(ctx, icon10), (10, 10));
            assert_eq!(icon_size(ctx, icon20), (20, 20));
            assert_eq!(icon_size(ctx, cur), (16, 16));

            let cls = 0x1_0000;
            crate::guest::write_bytes(&mut ctx.memory, cls, b"Static\0");
            let hwnd = CreateWindowExA(
                ctx,
                0,
                Ptr::new(cls),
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
            assert!(!hwnd.is_null());

            // WM_SETICON / WM_GETICON ICON_BIG + InternalGetWindowIcon copy.
            assert_eq!(SendMessageA(ctx, hwnd, WM_SETICON, ICON_BIG, icon10), 0);
            assert_eq!(SendMessageA(ctx, hwnd, WM_GETICON, ICON_BIG, 0), icon10);
            let c1 = InternalGetWindowIcon(ctx, hwnd, ICON_BIG);
            assert!(c1 != 0 && c1 != icon10);
            assert_eq!(icon_size(ctx, c1), (10, 10));
            assert_eq!(DestroyIcon(ctx, c1), 1);

            // Replace ICON_BIG returns previous icon.
            assert_eq!(
                SendMessageA(ctx, hwnd, WM_SETICON, ICON_BIG, icon20),
                icon10
            );
            assert_eq!(SendMessageA(ctx, hwnd, WM_GETICON, ICON_BIG, 0), icon20);

            // ICON_SMALL2 synthesizes and caches a small icon when ICON_SMALL is unset.
            let sm2a = SendMessageA(ctx, hwnd, WM_GETICON, ICON_SMALL2, 0);
            let sm2b = SendMessageA(ctx, hwnd, WM_GETICON, ICON_SMALL2, 0);
            assert!(sm2a != 0 && sm2a == sm2b);
            assert_eq!(icon_size(ctx, sm2a), (16, 16));

            // Setting ICON_SMALL makes both ICON_SMALL and ICON_SMALL2 return it.
            assert_eq!(SendMessageA(ctx, hwnd, WM_SETICON, ICON_SMALL, icon10), 0);
            assert_eq!(SendMessageA(ctx, hwnd, WM_GETICON, ICON_SMALL, 0), icon10);
            assert_eq!(SendMessageA(ctx, hwnd, WM_GETICON, ICON_SMALL2, 0), icon10);
            let c2 = InternalGetWindowIcon(ctx, hwnd, ICON_SMALL);
            assert!(c2 != 0 && c2 != icon10);
            assert_eq!(icon_size(ctx, c2), (10, 10));
            assert_eq!(DestroyIcon(ctx, c2), 1);

            assert_eq!(DestroyIcon(ctx, icon10), 1);
            assert_eq!(DestroyIcon(ctx, icon20), 1);
            assert_eq!(DestroyCursor(ctx, cur), 1);
        },
    );
}

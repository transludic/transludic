use crate::{
    HANDLE, Ptr, gdi32,
    test_util::{context_of, in_own_process},
    user32::{
        CopyIcon, CreateIconIndirect, DestroyCursor, DestroyIcon, GetIconInfo, LoadCursorA,
        LoadIconA,
    },
};

const ERROR_INVALID_CURSOR_HANDLE: u32 = 1402;
const IDI_APPLICATION: u32 = 32512;
const IDC_ARROW: u32 = 32512;

#[test]
fn copy_icon_duplicates_icons_cursors_and_standins() {
    in_own_process(
        concat!(
            module_path!(),
            "::copy_icon_duplicates_icons_cursors_and_standins"
        ),
        || {
            let mut ctx = context_of(0x20_0000);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            let ctx = &mut ctx;

            // Invalid / NULL handles fail with ERROR_INVALID_CURSOR_HANDLE.
            crate::kernel32::set_last_error(0);
            assert_eq!(CopyIcon(ctx, 0), 0);
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_CURSOR_HANDLE);

            crate::kernel32::set_last_error(0);
            assert_eq!(CopyIcon(ctx, 0xdead_beef), 0);
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_CURSOR_HANDLE);

            // Real color icon from CreateIconIndirect: CopyIcon produces an independent clone.
            let mask = gdi32::CreateBitmap(ctx, 8, 8, 1, 1, 0);
            let color = gdi32::new_bitmap(ctx, 8, 8);
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let old = gdi32::SelectObject(ctx, dc, color);
            gdi32::SetPixel(ctx, dc, 2, 3, gdi32::COLORREF::from_rgb(0x12, 0x34, 0x56));
            gdi32::SelectObject(ctx, dc, old);

            let ii_addr = 0x1_8000;
            ctx.memory
                .write::<[u32; 5]>(ii_addr, [1, 0, 0, mask.to_raw(), color.to_raw()]);
            let icon = CreateIconIndirect(ctx, ii_addr);
            assert_ne!(icon, 0);

            let copy = CopyIcon(ctx, icon);
            assert_ne!(copy, 0);
            assert_ne!(copy, icon);

            // Destroying the original must leave the copy intact.
            assert_eq!(DestroyIcon(ctx, icon), 1);
            assert_eq!(CopyIcon(ctx, icon), 0);
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_CURSOR_HANDLE);

            let out_addr = 0x1_8100;
            assert!(GetIconInfo(ctx, copy, out_addr));
            let [f_icon, hx, hy, c_mask, c_color]: [u32; 5] = ctx.memory.read(out_addr);
            assert_eq!(f_icon, 1);
            assert_eq!((hx, hy), (4, 4));
            assert_ne!(c_mask, 0);
            assert_ne!(c_color, 0);
            let old = gdi32::SelectObject(ctx, dc, HANDLE::from_raw(c_color));
            assert_eq!(
                gdi32::GetPixel(ctx, dc, 2, 3),
                gdi32::COLORREF::from_rgb(0x12, 0x34, 0x56).as_win32()
            );
            gdi32::SelectObject(ctx, dc, old);
            gdi32::DeleteObject(ctx, HANDLE::from_raw(c_mask));
            gdi32::DeleteObject(ctx, HANDLE::from_raw(c_color));
            assert_eq!(DestroyIcon(ctx, copy), 1);

            // Real cursor (fIcon == 0): CopyIcon preserves cursor type and hotspot.
            ctx.memory
                .write::<[u32; 5]>(ii_addr, [0, 3, 5, mask.to_raw(), color.to_raw()]);
            let cur = CreateIconIndirect(ctx, ii_addr);
            assert_ne!(cur, 0);
            let cur_copy = CopyIcon(ctx, cur);
            assert_ne!(cur_copy, 0);
            assert_ne!(cur_copy, cur);
            assert!(GetIconInfo(ctx, cur_copy, out_addr));
            let [f_cur, cx, cy, cm, cc]: [u32; 5] = ctx.memory.read(out_addr);
            assert_eq!(f_cur, 0);
            assert_eq!((cx, cy), (3, 5));
            gdi32::DeleteObject(ctx, HANDLE::from_raw(cm));
            gdi32::DeleteObject(ctx, HANDLE::from_raw(cc));
            assert_eq!(DestroyCursor(ctx, cur), 1);
            assert_eq!(DestroyCursor(ctx, cur_copy), 1);

            // Stand-in handles from LoadIconA / LoadCursorA also duplicate cleanly.
            let std_icon = LoadIconA(ctx, 0, Ptr::new(IDI_APPLICATION));
            let std_icon_copy = CopyIcon(ctx, std_icon);
            assert_ne!(std_icon_copy, 0);
            assert_ne!(std_icon_copy, std_icon);
            assert!(GetIconInfo(ctx, std_icon_copy, out_addr));
            let [fi, _, _, sm, sc]: [u32; 5] = ctx.memory.read(out_addr);
            assert_eq!(fi, 1);
            if sm != 0 {
                gdi32::DeleteObject(ctx, HANDLE::from_raw(sm));
            }
            if sc != 0 {
                gdi32::DeleteObject(ctx, HANDLE::from_raw(sc));
            }
            DestroyIcon(ctx, std_icon_copy);

            let std_cur = LoadCursorA(ctx, 0, Ptr::new(IDC_ARROW));
            let std_cur_copy = CopyIcon(ctx, std_cur);
            assert_ne!(std_cur_copy, 0);
            assert!(GetIconInfo(ctx, std_cur_copy, out_addr));
            let [fc, _, _, sm2, sc2]: [u32; 5] = ctx.memory.read(out_addr);
            assert_eq!(fc, 0);
            if sm2 != 0 {
                gdi32::DeleteObject(ctx, HANDLE::from_raw(sm2));
            }
            if sc2 != 0 {
                gdi32::DeleteObject(ctx, HANDLE::from_raw(sc2));
            }
            DestroyCursor(ctx, std_cur_copy);

            gdi32::DeleteDC(ctx, dc);
            gdi32::DeleteObject(ctx, mask);
            gdi32::DeleteObject(ctx, color);
        },
    );
}

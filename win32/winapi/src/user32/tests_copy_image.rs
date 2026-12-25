//! Unit tests for CopyImage (bitmaps, icons, cursors, LR_COPYDELETEORG, LR_COPYRETURNORG).

use crate::{
    HANDLE, gdi32,
    test_util::{context_of, in_own_process},
    user32::*,
};

const IMAGE_BITMAP: u32 = 0;
const IMAGE_ICON: u32 = 1;
const IMAGE_CURSOR: u32 = 2;
const LR_COPYRETURNORG: u32 = 0x0004;
const LR_COPYDELETEORG: u32 = 0x0008;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x8_0000);
    ctx.cpu.regs.esp = 0x1f_0000;
}

#[test]
fn copy_image_bitmap_and_icon_resize() {
    in_own_process(
        concat!(module_path!(), "::copy_image_bitmap_and_icon_resize"),
        || {
            let mut ctx = context_of(0x20_0000);
            let ctx = &mut ctx;
            setup(ctx);

            // Copy & resize bitmap.
            let bmp = gdi32::CreateBitmap(ctx, 8, 8, 1, 32, 0).to_raw();
            assert_ne!(bmp, 0);
            let copy = CopyImage(ctx, bmp, IMAGE_BITMAP, 16, 12, 0);
            assert_ne!(copy, 0);
            assert_ne!(copy, bmp);
            let bm_out = 0x1_0000;
            assert_ne!(
                gdi32::GetObjectW(ctx, HANDLE::from_raw(copy), 24, bm_out),
                0
            );
            assert_eq!(ctx.memory.read::<i32>(bm_out + 4), 16);
            assert_eq!(ctx.memory.read::<i32>(bm_out + 8), 12);

            // LR_COPYRETURNORG returns original when size matches.
            assert_eq!(
                CopyImage(ctx, bmp, IMAGE_BITMAP, 0, 0, LR_COPYRETURNORG),
                bmp
            );

            // LR_COPYDELETEORG deletes original bitmap.
            let copy2 = CopyImage(ctx, bmp, IMAGE_BITMAP, 4, 4, LR_COPYDELETEORG);
            assert_ne!(copy2, 0);
            assert_eq!(gdi32::GetObjectType(ctx, HANDLE::from_raw(bmp)), 0);
            gdi32::DeleteObject(ctx, HANDLE::from_raw(copy));
            gdi32::DeleteObject(ctx, HANDLE::from_raw(copy2));

            // Copy & resize icon.
            let and_bits = 0x1_0100;
            let xor_bits = 0x1_0200;
            let icon = CreateIcon(ctx, 0, 16, 16, 1, 1, and_bits, xor_bits);
            assert_ne!(icon, 0);
            let icon2 = CopyImage(ctx, icon, IMAGE_ICON, 32, 32, 0);
            assert_ne!(icon2, 0);
            assert_ne!(icon2, icon);
            let info = 0x1_0300;
            assert!(GetIconInfo(ctx, icon2, info));
            let mask = ctx.memory.read::<u32>(info + 12);
            assert_ne!(
                gdi32::GetObjectW(ctx, HANDLE::from_raw(mask), 24, bm_out),
                0
            );
            assert_eq!(ctx.memory.read::<i32>(bm_out + 4), 32);
            gdi32::DeleteObject(ctx, HANDLE::from_raw(mask));
            DestroyIcon(ctx, icon);
            DestroyIcon(ctx, icon2);

            // Invalid type / handle fails.
            assert_eq!(CopyImage(ctx, 0, IMAGE_CURSOR, 16, 16, 0), 0);
            assert_eq!(CopyImage(ctx, 0, 99, 16, 16, 0), 0);
        },
    );
}

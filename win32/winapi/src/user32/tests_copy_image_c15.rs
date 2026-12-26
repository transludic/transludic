//! Regression test for C15: CopyImage(IMAGE_BITMAP, LR_CREATEDIBSECTION) must create a
//! DIB section (with valid non-null bmBits and copied pixels) instead of a DDB.

use crate::{
    HANDLE, Ptr, gdi32,
    test_util::{context_of, in_own_process},
    user32::*,
};

const IMAGE_BITMAP: u32 = 0;
const LR_MONOCHROME: u32 = 0x0001;
const LR_COPYRETURNORG: u32 = 0x0004;
const LR_COPYDELETEORG: u32 = 0x0008;
const LR_CREATEDIBSECTION: u32 = 0x2000;
const DIBSECTION_SIZE: i32 = 84;
const BITMAP_SIZE: i32 = 24;

fn setup(ctx: &mut runtime::Context) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x30_0000, 0x8_0000);
    crate::kernel32::mappings().set_limit(0x30_0000);
    ctx.cpu.regs.esp = 0x3e_0000;
}

#[test]
fn copy_image_lr_createdibsection_returns_dib_section_with_bits() {
    in_own_process(
        concat!(
            module_path!(),
            "::copy_image_lr_createdibsection_returns_dib_section_with_bits"
        ),
        || {
            let mut ctx = context_of(0x40_0000);
            let ctx = &mut ctx;
            setup(ctx);

            // Create a 4x4 32-bpp DDB and paint pixel (1, 1) red (COLORREF 0x000000FF).
            let src = gdi32::CreateBitmap(ctx, 4, 4, 1, 32, 0).to_raw();
            assert_ne!(src, 0);
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let old = gdi32::SelectObject(ctx, dc, HANDLE::from_raw(src));
            gdi32::SetPixel(ctx, dc, 1, 1, gdi32::COLORREF::from_rgb(0xee, 0x22, 0x44));
            gdi32::SelectObject(ctx, dc, old);

            // Verify source is a DDB (GetObject returns 24 bytes, bmBits == 0).
            let ds_buf = 0x3f_0000;
            assert_eq!(
                gdi32::GetObjectW(ctx, HANDLE::from_raw(src), DIBSECTION_SIZE, ds_buf),
                BITMAP_SIZE as u32
            );
            assert_eq!(ctx.memory.read::<u32>(ds_buf + 20), 0);

            // CopyImage with LR_CREATEDIBSECTION (and LR_MONOCHROME which must be ignored
            // per Wine cursoricon.c CopyImage) must produce a DIB section with non-null bmBits.
            let dib = CopyImage(
                ctx,
                src,
                IMAGE_BITMAP,
                0,
                0,
                LR_CREATEDIBSECTION | LR_MONOCHROME,
            );
            assert_ne!(dib, 0);
            assert_ne!(dib, src);
            assert_eq!(
                gdi32::GetObjectW(ctx, HANDLE::from_raw(dib), DIBSECTION_SIZE, ds_buf),
                DIBSECTION_SIZE as u32,
                "CopyImage with LR_CREATEDIBSECTION must return a DIB section"
            );
            let bm_bits = ctx.memory.read::<u32>(ds_buf + 20);
            assert_ne!(bm_bits, 0, "DIB section must have non-null bmBits");
            assert_eq!(ctx.memory.read::<i32>(ds_buf + 4), 4);
            assert_eq!(ctx.memory.read::<i32>(ds_buf + 8), 4);
            assert_eq!(ctx.memory.read::<u16>(ds_buf + 18), 32);

            // Verify the copied pixel value via GetPixel on the DIB section.
            let old2 = gdi32::SelectObject(ctx, dc, HANDLE::from_raw(dib));
            let px = gdi32::GetPixel(ctx, dc, 1, 1);
            assert_eq!(px, gdi32::COLORREF::from_rgb(0xee, 0x22, 0x44).as_win32());
            gdi32::SelectObject(ctx, dc, old2);

            // LR_COPYRETURNORG | LR_CREATEDIBSECTION on a DDB must NOT return the DDB itself.
            let dib2 = CopyImage(
                ctx,
                src,
                IMAGE_BITMAP,
                0,
                0,
                LR_CREATEDIBSECTION | LR_COPYRETURNORG,
            );
            assert_ne!(dib2, 0);
            assert_ne!(dib2, src);
            assert_eq!(
                gdi32::GetObjectW(ctx, HANDLE::from_raw(dib2), DIBSECTION_SIZE, ds_buf),
                DIBSECTION_SIZE as u32
            );

            gdi32::DeleteDC(ctx, dc);
            gdi32::DeleteObject(ctx, HANDLE::from_raw(src));
            gdi32::DeleteObject(ctx, HANDLE::from_raw(dib));
            gdi32::DeleteObject(ctx, HANDLE::from_raw(dib2));
            let _ = Ptr::<u8>::new(0);
        },
    );
}

#[test]
fn copy_image_non_display_depth_ddb_and_lr_copydeleteorg() {
    in_own_process(
        concat!(
            module_path!(),
            "::copy_image_non_display_depth_ddb_and_lr_copydeleteorg"
        ),
        || {
            let mut ctx = context_of(0x40_0000);
            let ctx = &mut ctx;
            setup(ctx);

            // 2x2 24-bpp DDB (non-display depth on 32-bpp display -> SelectObject refuses it).
            // 24-bpp CreateBitmap rows are WORD-aligned (stride = 6 bytes per 2-pixel row).
            let bits_addr = 0x3f_1000u32;
            let row0: [u8; 6] = [0x11, 0x22, 0xee, 0x44, 0x55, 0x66]; // (0,0)=RGB(ee,22,11)
            let row1: [u8; 6] = [0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc];
            crate::guest::write_bytes(&mut ctx.memory, bits_addr, &row0);
            crate::guest::write_bytes(&mut ctx.memory, bits_addr + 6, &row1);

            let src24 = gdi32::CreateBitmap(ctx, 2, 2, 1, 24, bits_addr).to_raw();
            assert_ne!(src24, 0);

            // Confirm SelectObject refuses the 24-bpp DDB on 32-bpp display (N1 precondition).
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            assert!(gdi32::SelectObject(ctx, dc, HANDLE::from_raw(src24)).is_null());

            // CopyImage with LR_COPYDELETEORG must decode & copy pixels (not black!) and delete src24.
            let copied = CopyImage(ctx, src24, IMAGE_BITMAP, 0, 0, LR_COPYDELETEORG);
            assert_ne!(copied, 0);
            assert_ne!(copied, src24);
            // Original deleted on success.
            let obj_buf = 0x3f_2000u32;
            assert_eq!(
                gdi32::GetObjectW(ctx, HANDLE::from_raw(src24), BITMAP_SIZE, obj_buf),
                0
            );
            // Copied pixel matches RGB(0xee, 0x22, 0x11).
            let old = gdi32::SelectObject(ctx, dc, HANDLE::from_raw(copied));
            assert!(!old.is_null());
            let px = gdi32::GetPixel(ctx, dc, 0, 0);
            assert_eq!(px, gdi32::COLORREF::from_rgb(0xee, 0x22, 0x11).as_win32());
            gdi32::SelectObject(ctx, dc, old);
            gdi32::DeleteObject(ctx, HANDLE::from_raw(copied));

            // Failure path with LR_COPYDELETEORG: if source cannot be read, CopyImage must
            // return 0 and MUST NOT delete the original handle.
            let bad24 = gdi32::CreateBitmap(ctx, 2, 2, 1, 24, bits_addr).to_raw();
            assert_ne!(bad24, 0);
            if let Some(gdi32::Object::Bitmap(b)) =
                gdi32::lock().objects.get_mut(HANDLE::from_raw(bad24))
            {
                let bm = std::sync::Arc::get_mut(b).expect("unique bitmap handle");
                bm.pixels = 0xffff_f000;
            }
            let failed = CopyImage(ctx, bad24, IMAGE_BITMAP, 0, 0, LR_COPYDELETEORG);
            assert_eq!(failed, 0, "unreadable source must fail CopyImage");
            assert_eq!(
                gdi32::GetObjectW(ctx, HANDLE::from_raw(bad24), BITMAP_SIZE, obj_buf),
                BITMAP_SIZE as u32,
                "LR_COPYDELETEORG must NOT delete the original bitmap when CopyImage fails"
            );

            gdi32::DeleteDC(ctx, dc);
            gdi32::DeleteObject(ctx, HANDLE::from_raw(bad24));
        },
    );
}

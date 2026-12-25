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

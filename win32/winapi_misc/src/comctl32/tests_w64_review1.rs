//! Bitmaps put into an image list by a 64-bit program, whose BITMAP is 32 bytes (ticket 3574).
//! Recording: winapi's gdi32/testdata/w64_review1.w64.wine.txt, rows "ImageList_...".
// provenance: clean (recording gdi32/testdata/w64_review1.w64.wine.txt (Wine 12, 64-bit))
#![cfg(feature = "x64")]

use super::*;
use crate::test_util::{call_win64, in_own_process};

/// Rows "ImageList_Add of 32x16 to a 16x16 list: 0" and "ImageList_GetImageCount: 2".
#[test]
fn image_list_add_of_two_images_64() {
    in_own_process(
        concat!(module_path!(), "::image_list_add_of_two_images_64"),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
            const ILC_COLOR32: u64 = 0x20;
            let args = [16, 16, ILC_COLOR32, 4, 4];
            let list = call_win64(&mut ctx, ImageList_Create_win64, &args);
            assert_ne!(list, 0);
            ctx.cpu.long_mode = true;
            let bitmap = crate::gdi32::CreateBitmap(&mut ctx, 32, 16, 1, 32, 0).to_raw();
            assert_ne!(bitmap, 0);
            let args = [list, bitmap.into(), 0];
            let at = call_win64(&mut ctx, ImageList_Add_win64, &args) as i32;
            assert_eq!(at, 0);
            let count = call_win64(&mut ctx, ImageList_GetImageCount_win64, &[list]) as i32;
            assert_eq!(count, 2);
        },
    );
}

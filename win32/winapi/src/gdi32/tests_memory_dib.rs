//! DeleteObject of a DIB over memory GDI doesn't own (a DirectDraw surface's DC bitmap) keeps the
//! memory; a DIB section's is released. Wine: dlls/win32u/dib.c memory_dib_DeleteObject (the
//! NtGdiDdDDICreateDCFromMemory bitmap: the handle and color table only) and DIB_DeleteObject
//! (NtFreeVirtualMemory of the bits).

use crate::{
    Ptr,
    gdi32::{Bitmap, DeleteObject, HGDIOBJ},
    test_util::{context_of, in_own_process},
};

const MEM_COMMIT: u32 = 0x1000;
const MEM_RELEASE: u32 = 0x8000;
const PAGE_READWRITE: u32 = 0x04;

fn dib_over_new_memory(ctx: &mut runtime::Context, foreign_bits: bool) -> (HGDIOBJ, u32) {
    let bits = crate::kernel32::VirtualAlloc(ctx, Ptr::new(0), 0x1000, MEM_COMMIT, PAGE_READWRITE);
    assert_ne!(bits, 0);
    let mut bmp = Bitmap::new_simple(16, 16, bits);
    bmp.dib = true;
    bmp.foreign_bits = foreign_bits;
    let (h, _) = crate::gdi32::lock().new_bitmap_handle(bmp);
    (h, bits)
}

#[test]
fn delete_keeps_memory_it_does_not_own() {
    in_own_process(
        concat!(module_path!(), "::delete_keeps_memory_it_does_not_own"),
        || {
            let mut ctx = context_of(0x40_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            // The surface's memory: still allocated after DeleteObject (MEM_RELEASE succeeds).
            let (h, bits) = dib_over_new_memory(ctx, true);
            assert!(DeleteObject(ctx, h));
            assert!(crate::kernel32::VirtualFree(
                ctx,
                Ptr::new(bits),
                0,
                MEM_RELEASE
            ));
            // A DIB section's bits go with it (a second release fails).
            let (h, bits) = dib_over_new_memory(ctx, false);
            assert!(DeleteObject(ctx, h));
            assert!(!crate::kernel32::VirtualFree(
                ctx,
                Ptr::new(bits),
                0,
                MEM_RELEASE
            ));
        },
    );
}

//! gdi32 fixes from the 2026-12-09 retro review (issues 0999-1015), each test failing before
//! its fix. Expected values: Microsoft docs where they give them, else Wine 12
//! (dlls/gdi32/tests, dlls/win32u), cited per test.

use runtime::Context;

use crate::{gdi32, kernel32};

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// Issue 1005. Wine: dlls/gdi32/tests/bitmap.c test_bitmap (0x7ffffff + 1 wide is NULL with
/// ERROR_INVALID_PARAMETER) and test_CreateBitmap (a 0 width is the stock 1x1 bitmap);
/// dlls/win32u/bitmap.c NtGdiCreateBitmap (a size whose stride * height overflows 32 bits is NULL
/// with ERROR_INVALID_PARAMETER, where w * h * 4 used to wrap to a 4-byte block).
#[test]
fn create_bitmap_size_limits() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::create_bitmap_size_limits"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            kernel32::set_last_error(0xdead_beef);
            assert!(gdi32::CreateBitmap(ctx, 0x800_0000, 1, 1, 1, 0).is_null());
            assert_eq!(kernel32::last_error(), 87);

            kernel32::set_last_error(0xdead_beef);
            assert!(gdi32::CreateBitmap(ctx, 0x1_0000, 0x1_0000, 1, 32, 0).is_null());
            assert_eq!(kernel32::last_error(), 87);

            // Too big for the 256 KB heap: NULL, not a wrapped or short block.
            kernel32::set_last_error(0xdead_beef);
            assert!(gdi32::CreateBitmap(ctx, 0x1000, 0x1000, 1, 32, 0).is_null());
            assert_eq!(kernel32::last_error(), 8);

            assert_eq!(
                gdi32::CreateBitmap(ctx, 0, 1, 0, 0, 0),
                gdi32::default_bitmap()
            );
            assert!(!gdi32::CreateBitmap(ctx, 4, -4, 1, 32, 0).is_null());
        },
    );
}

fn object_count() -> usize {
    gdi32::lock().objects.iter().count()
}

/// Issue 1004. Wine: dlls/win32u/gdiobj.c init_gdi_objects makes each stock object once and
/// GetStockObject returns that handle (Microsoft docs: stock objects need not be deleted); the
/// same handle each call, and no object made per call.
#[test]
fn stock_objects_are_one_handle() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::stock_objects_are_one_handle"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // WHITE_BRUSH, BLACK_BRUSH, NULL_BRUSH, BLACK_PEN, NULL_PEN, DC_PEN.
            let arg = |n: u32| {
                <Result<gdi32::GetStockObjectArg, u32> as crate::FromABIParam>::from_abi(n)
            };
            for which in [0, 4, 5, 7, 8, 19] {
                let first = gdi32::GetStockObject(ctx, arg(which));
                assert!(!first.is_null());
                let n = object_count();
                for _ in 0..10 {
                    assert_eq!(gdi32::GetStockObject(ctx, arg(which)), first, "{which}");
                }
                assert_eq!(object_count(), n, "{which}: an object per call");
            }
        },
    );
}

/// Issue 1007. Wine: dlls/win32u/bitmap.c BITMAP_DeleteObject frees the bitmap's bits: a
/// create/delete loop runs in bounded memory (here 4 MB of guest memory; 400 64x64
/// bitmaps are 6.4 MB).
#[test]
fn delete_object_frees_bitmap_pixels() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::delete_object_frees_bitmap_pixels"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            for i in 0..200 {
                let b = gdi32::CreateBitmap(ctx, 64, 64, 1, 32, 0);
                assert!(!b.is_null(), "bitmap {i}: the heap ran out");
                assert!(gdi32::DeleteObject(ctx, b));
                let c = gdi32::CreateCompatibleBitmap(ctx, gdi32::HDC::null(), 64, 64);
                assert!(!c.is_null(), "compatible bitmap {i}: the heap ran out");
                assert!(gdi32::DeleteObject(ctx, c));
            }
        },
    );
}

/// Review of issue 1007: a new bitmap is black (Wine: dlls/win32u/bitmap.c NtGdiCreateBitmap
/// callocs its bits), even in the heap block a deleted, painted one of the same size had.
#[test]
fn new_bitmap_after_delete_is_black() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::new_bitmap_after_delete_is_black"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let pixels = |h: gdi32::HBITMAP| match gdi32::lock().objects.get(h) {
                Some(gdi32::Object::Bitmap(b)) => b.pixels,
                _ => panic!("not a bitmap"),
            };
            for make in 0..2 {
                let create = |ctx: &mut Context| {
                    if make == 0 {
                        gdi32::CreateBitmap(ctx, 8, 8, 1, 32, 0)
                    } else {
                        gdi32::CreateCompatibleBitmap(ctx, gdi32::HDC::null(), 8, 8)
                    }
                };
                let a = create(ctx);
                let at = pixels(a);
                assert!(crate::guest::fill(&mut ctx.memory, at, 8 * 8 * 4, 0xff));
                assert!(gdi32::DeleteObject(ctx, a));
                let b = create(ctx);
                let bt = pixels(b);
                let bits = crate::guest::bytes(&ctx.memory, bt, 8 * 8 * 4)
                    .unwrap()
                    .to_vec();
                assert!(
                    bits.iter().all(|&x| x == 0),
                    "bitmap {make} at {bt:#x} (was {at:#x}) isn't black"
                );
                assert!(gdi32::DeleteObject(ctx, b));
            }
        },
    );
}

/// Issue 1002. Wine: dlls/gdi32/tests/bitmap.c test_CreateBitmap (a new memory DC holds the
/// stock 1x1 bitmap, which outlives it): CreateCompatibleDC/DeleteDC leaves no object behind.
#[test]
fn delete_dc_leaves_no_bitmap() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::delete_dc_leaves_no_bitmap"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let n = object_count();
            for _ in 0..10 {
                let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
                assert!(!dc.is_null());
                assert!(gdi32::DeleteDC(ctx, dc));
            }
            assert_eq!(object_count(), n);
        },
    );
}

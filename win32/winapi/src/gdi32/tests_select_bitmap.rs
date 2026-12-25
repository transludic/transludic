// SPDX-License-Identifier: Apache-2.0
//! SelectObject bitmap validation: reject non-memory DCs (display, window, metafile) and
//! reject incompatible DDB depths while accepting 1-bpp, device-depth DDBs and any-depth DIB
//! sections.
// Wine: dlls/gdi32/tests/bitmap.c (lines 2660..2740), dlls/gdi32/tests/dc.c (line 783)

use runtime::Context;

use crate::{Ptr, gdi32, user32};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

#[test]
fn select_bitmap_rejects_display_dc_and_incompatible_ddb_depths() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::select_bitmap_rejects_display_dc_and_incompatible_ddb_depths"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;

            // Display DC from GetDC(0): SelectObject with a bitmap must fail (NULL).
            let screen_dc = user32::GetDC(ctx, user32::HWND::null());
            assert!(!screen_dc.is_null());
            let compat = gdi32::CreateCompatibleBitmap(ctx, screen_dc, 10, 10);
            assert!(!compat.is_null());
            assert!(gdi32::SelectObject(ctx, screen_dc, compat).is_null());
            user32::ReleaseDC(ctx, user32::HWND::null(), screen_dc);

            // Display DC from CreateDCA("DISPLAY", ...): also rejected.
            let name = 0x3f_2000;
            assert!(crate::guest::write_cstr(&mut ctx.memory, name, b"DISPLAY"));
            let disp_dc = gdi32::CreateDCA(ctx, name, 0, 0, 0);
            assert!(!disp_dc.is_null());
            assert!(gdi32::SelectObject(ctx, disp_dc, compat).is_null());
            gdi32::DeleteDC(ctx, disp_dc);

            // Memory DC accepts compatible DDB, 1-bpp DDB, and re-selecting current bitmap.
            let memdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            assert!(!memdc.is_null());
            let old = gdi32::SelectObject(ctx, memdc, compat);
            assert!(!old.is_null());
            assert_eq!(gdi32::SelectObject(ctx, memdc, compat), compat);
            assert_eq!(gdi32::SelectObject(ctx, memdc, old), compat);
            gdi32::DeleteObject(ctx, compat);

            let mono = gdi32::CreateBitmap(ctx, 10, 10, 1, 1, 0);
            assert!(!mono.is_null());
            let prev = gdi32::SelectObject(ctx, memdc, mono);
            assert!(!prev.is_null());
            assert_eq!(gdi32::SelectObject(ctx, memdc, prev), mono);
            gdi32::DeleteObject(ctx, mono);

            // Incompatible DDB depths (4, 8, 15->16, 16, 24) are rejected on a 32-bpp display,
            // while 32-bpp DDB is accepted (bitmap.c:2719).
            for depth in [4u32, 8, 15, 16, 24] {
                let ddb = gdi32::CreateBitmap(ctx, 10, 10, 1, depth, 0);
                assert!(!ddb.is_null());
                assert!(
                    gdi32::SelectObject(ctx, memdc, ddb).is_null(),
                    "depth {depth} DDB should be rejected"
                );
                gdi32::DeleteObject(ctx, ddb);
            }
            let ddb32 = gdi32::CreateBitmap(ctx, 10, 10, 1, 32, 0);
            assert!(!ddb32.is_null());
            let prev = gdi32::SelectObject(ctx, memdc, ddb32);
            assert!(!prev.is_null());
            assert_eq!(gdi32::SelectObject(ctx, memdc, prev), ddb32);
            gdi32::DeleteObject(ctx, ddb32);

            // DIB sections of ANY depth (1, 4, 8, 16, 24, 32) are accepted into a memory DC.
            for bpp in [1u16, 4, 8, 16, 24, 32] {
                let mut bi = Vec::new();
                bi.extend_from_slice(&40u32.to_le_bytes());
                bi.extend_from_slice(&8i32.to_le_bytes());
                bi.extend_from_slice(&8i32.to_le_bytes());
                bi.extend_from_slice(&1u16.to_le_bytes());
                bi.extend_from_slice(&bpp.to_le_bytes());
                bi.extend_from_slice(&[0; 24]);
                if bpp <= 8 {
                    bi.extend(std::iter::repeat_n(0u8, (1usize << bpp) * 4));
                }
                assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
                let dib =
                    gdi32::CreateDIBSection(ctx, memdc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
                assert!(!dib.is_null(), "CreateDIBSection {bpp}bpp");
                let prev = gdi32::SelectObject(ctx, memdc, dib);
                assert!(!prev.is_null(), "SelectObject {bpp}bpp DIB section");
                assert_eq!(gdi32::SelectObject(ctx, memdc, prev), dib);
                gdi32::DeleteObject(ctx, dib);
            }

            gdi32::DeleteDC(ctx, memdc);
        },
    );
}

// SPDX-License-Identifier: Apache-2.0
//! SaveDC/RestoreDC bring back the DC's objects and attributes, and SelectObject on a WMF DC
//! selects only pens, brushes and fonts. Expected values are Wine's: dlls/gdi32/tests/metafile.c
//! test_emf_select (lines 4810-4825: the pen selected before SaveDC is back after RestoreDC)
//! and test_mf_select (4533-4536: DEFAULT_PALETTE is NULL with ERROR_INVALID_FUNCTION), and
//! dlls/win32u/dc.c NtGdiRestoreDC (the brush, font, pen, text and background colors and
//! background mode the saved level had).

use crate::gdi32::{self, GetStockObjectArg, HDC, HGDIOBJ};

const ERROR_INVALID_FUNCTION: u32 = 1;

fn stock(ctx: &mut runtime::Context, which: GetStockObjectArg) -> HGDIOBJ {
    gdi32::GetStockObject(ctx, Ok(which))
}

/// metafile.c test_emf_select 4810-4825.
#[test]
fn emf_restore_dc_brings_back_the_pen() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::emf_restore_dc_brings_back_the_pen"),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            let ctx = &mut ctx;
            let hdc = gdi32::CreateEnhMetaFileA(ctx, HDC::null(), 0, 0, 0);
            assert!(!hdc.is_null());
            let black = stock(ctx, GetStockObjectArg::BLACK_PEN);
            let pen = gdi32::CreatePen(ctx, 0, 1, gdi32::COLORREF::from_rgb(1, 1, 1));
            assert_eq!(gdi32::SelectObject(ctx, hdc, pen), black);
            assert_eq!(gdi32::SaveDC(ctx, hdc), 1);
            assert_eq!(gdi32::SelectObject(ctx, hdc, black), pen);
            assert!(gdi32::RestoreDC(ctx, hdc, -1));
            assert_eq!(gdi32::SelectObject(ctx, hdc, black), pen);
            assert!(!gdi32::RestoreDC(ctx, hdc, -5));
        },
    );
}

/// NtGdiRestoreDC: the brush, font, colors and mode come back, level by level.
#[test]
fn restore_dc_brings_back_objects_and_attributes() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::restore_dc_brings_back_objects_and_attributes"
        ),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let white = stock(ctx, GetStockObjectArg::WHITE_BRUSH);
            let gray = stock(ctx, GetStockObjectArg::GRAY_BRUSH);
            let black_brush = stock(ctx, GetStockObjectArg::BLACK_BRUSH);
            let font = stock(ctx, GetStockObjectArg::ANSI_VAR_FONT);
            gdi32::SetTextColor(ctx, hdc, 0x123456);
            gdi32::SetBkMode(ctx, hdc, 1); // TRANSPARENT
            gdi32::SelectObject(ctx, hdc, gray);
            assert_eq!(gdi32::SaveDC(ctx, hdc), 1);
            let sys = gdi32::SelectObject(ctx, hdc, font);
            gdi32::SetTextColor(ctx, hdc, 0x654321);
            assert_eq!(gdi32::SaveDC(ctx, hdc), 2);
            gdi32::SelectObject(ctx, hdc, black_brush);
            gdi32::SetBkMode(ctx, hdc, 2); // OPAQUE

            assert!(gdi32::RestoreDC(ctx, hdc, -1));
            assert_eq!(gdi32::GetTextColor(ctx, hdc), 0x654321);
            assert_eq!(gdi32::GetBkMode(ctx, hdc), 1);
            assert_eq!(gdi32::SelectObject(ctx, hdc, white), gray);
            assert!(gdi32::RestoreDC(ctx, hdc, 1));
            assert_eq!(gdi32::GetTextColor(ctx, hdc), 0x123456);
            assert_eq!(gdi32::SelectObject(ctx, hdc, white), gray);
            assert_eq!(gdi32::SelectObject(ctx, hdc, font), sys);
            assert!(!gdi32::RestoreDC(ctx, hdc, -1));
        },
    );
}

/// metafile.c test_mf_select 4533-4536.
#[test]
fn wmf_select_palette_is_invalid_function() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::wmf_select_palette_is_invalid_function"),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            let ctx = &mut ctx;
            let hdc = gdi32::CreateMetaFileA(ctx, 0);
            assert!(!hdc.is_null());
            let pal = stock(ctx, GetStockObjectArg::DEFAULT_PALETTE);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(gdi32::SelectObject(ctx, hdc, pal).is_null());
            assert_eq!(crate::kernel32::last_error(), ERROR_INVALID_FUNCTION);
        },
    );
}

/// Wine dlls/win32u/dc.c: SaveDC keeps bare handles (578-582) and NtGdiRestoreDC selects them
/// again through NtGdiSelectBitmap/Brush/Font/Pen (705-708), which fail on a handle deleted
/// since: the current object stays selected (RestoreDC still TRUE).
#[test]
fn restore_dc_keeps_current_when_saved_object_was_deleted() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::restore_dc_keeps_current_when_saved_object_was_deleted"
        ),
        || {
            const OBJ_BRUSH: u32 = 2;
            const OBJ_BITMAP: u32 = 7;
            let mut ctx = crate::test_util::context_of(4 << 20);
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
            ctx.memory.null_page = false;
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let b = gdi32::CreateCompatibleBitmap(ctx, hdc, 4, 4);
            let other = gdi32::CreateCompatibleBitmap(ctx, hdc, 4, 4);
            let br = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF::from_rgb(1, 2, 3));
            let br2 = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF::from_rgb(4, 5, 6));
            assert!(!b.is_null() && !other.is_null() && !br.is_null() && !br2.is_null());
            gdi32::SelectObject(ctx, hdc, b);
            gdi32::SelectObject(ctx, hdc, br);
            assert_eq!(gdi32::SaveDC(ctx, hdc), 1);
            assert_eq!(gdi32::SelectObject(ctx, hdc, other), b);
            assert_eq!(gdi32::SelectObject(ctx, hdc, br2), br);
            assert!(gdi32::DeleteObject(ctx, b));
            assert!(gdi32::DeleteObject(ctx, br));
            assert!(gdi32::RestoreDC(ctx, hdc, -1));
            assert_eq!(gdi32::GetCurrentObject(ctx, hdc, OBJ_BITMAP), other);
            assert_eq!(gdi32::GetCurrentObject(ctx, hdc, OBJ_BRUSH), br2);
        },
    );
}

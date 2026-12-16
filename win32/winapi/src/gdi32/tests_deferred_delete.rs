// SPDX-License-Identifier: Apache-2.0
//! DeleteObject of an object a DC has selected. Expected values are Wine 12's, from the probe
//! tools/wineprobe/gdi32_delete_selected.c (deusex-web; win32u gdiobj.c NtGdiDeleteObjectApp's
//! selcount): TRUE, the object stays valid and in use until no DC has it selected, then it is
//! gone (GetObjectType 0, DeleteObject FALSE).
use runtime::Context;

use crate::gdi32::{self, COLORREF, HDC, HGDIOBJ};

const OBJ_PEN: u32 = 1;
const OBJ_BRUSH: u32 = 2;
const OBJ_FONT: u32 = 6;
const OBJ_BITMAP: u32 = 7;
const PATCOPY: u32 = 0x00f0_0021;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn obj(raw: u32) -> HGDIOBJ {
    HGDIOBJ::from_raw(raw)
}

/// The probe's selected(): delete while selected, delete again, deselect, gone.
fn deferred(ctx: &mut Context, hdc: HDC, h: HGDIOBJ, stock: HGDIOBJ, kind: u32, what: &str) {
    gdi32::SelectObject(ctx, hdc, h);
    assert!(gdi32::DeleteObject(ctx, h), "{what}: delete while selected");
    assert_eq!(
        gdi32::GetObjectType(ctx, h),
        kind,
        "{what}: type while selected"
    );
    assert_eq!(
        gdi32::GetCurrentObject(ctx, hdc, kind),
        h,
        "{what}: current"
    );
    assert!(
        gdi32::DeleteObject(ctx, h),
        "{what}: delete again while selected"
    );
    assert_eq!(gdi32::SelectObject(ctx, hdc, stock), h, "{what}: deselect");
    assert_eq!(
        gdi32::GetObjectType(ctx, h),
        0,
        "{what}: type after deselect"
    );
    assert!(
        !gdi32::DeleteObject(ctx, h),
        "{what}: delete after deselect"
    );
}

#[test]
fn delete_selected_objects_is_deferred() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::delete_selected_objects_is_deferred"),
        || {
            let ctx = &mut setup();
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let bmp = obj(gdi32::CreateBitmap(ctx, 4, 4, 1, 32, 0).to_raw());
            let old_bmp = gdi32::SelectObject(ctx, hdc, bmp);

            // A selected brush still paints after DeleteObject, and can be selected again.
            let br = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(0x12, 0x34, 0x56));
            gdi32::SelectObject(ctx, hdc, br);
            assert!(gdi32::DeleteObject(ctx, br));
            assert!(gdi32::PatBlt(ctx, hdc, 0, 0, 4, 4, PATCOPY));
            assert_eq!(gdi32::GetPixel(ctx, hdc, 1, 1), 0x56_3412);
            assert_eq!(gdi32::SelectObject(ctx, hdc, br), br);
            let white = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::WHITE_BRUSH));
            gdi32::SelectObject(ctx, hdc, white);
            assert_eq!(gdi32::GetObjectType(ctx, br), 0);

            let br = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(1, 2, 3));
            deferred(ctx, hdc, br, white, OBJ_BRUSH, "brush");
            let black = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::BLACK_PEN));
            let pen = obj(gdi32::CreatePen(ctx, 0, 1, COLORREF::from_rgb(1, 2, 3)).to_raw());
            deferred(ctx, hdc, pen, black, OBJ_PEN, "pen");
            let b2 = obj(gdi32::CreateBitmap(ctx, 2, 2, 1, 32, 0).to_raw());
            deferred(ctx, hdc, b2, bmp, OBJ_BITMAP, "bitmap");
            // A font goes through select_font, not the pen/brush/bitmap path.
            let font = gdi32::CreateFontA(ctx, 12, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, 0);
            let system = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::SYSTEM_FONT));
            deferred(ctx, hdc, font, system, OBJ_FONT, "font");

            // Selected into two DCs: it goes with the last deselection.
            let hdc2 = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let br = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(9, 9, 9));
            gdi32::SelectObject(ctx, hdc, br);
            gdi32::SelectObject(ctx, hdc2, br);
            assert!(gdi32::DeleteObject(ctx, br));
            gdi32::SelectObject(ctx, hdc, white);
            assert_eq!(gdi32::GetObjectType(ctx, br), OBJ_BRUSH);
            gdi32::SelectObject(ctx, hdc2, white);
            assert_eq!(gdi32::GetObjectType(ctx, br), 0);

            // Or with its DC.
            let br = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(7, 7, 7));
            gdi32::SelectObject(ctx, hdc2, br);
            assert!(gdi32::DeleteObject(ctx, br));
            assert!(gdi32::DeleteDC(ctx, hdc2));
            assert_eq!(gdi32::GetObjectType(ctx, br), 0);

            // A stock object: TRUE, kept.
            let stock = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::BLACK_BRUSH));
            assert!(gdi32::DeleteObject(ctx, stock));
            assert_eq!(gdi32::GetObjectType(ctx, stock), OBJ_BRUSH);

            gdi32::SelectObject(ctx, hdc, old_bmp);
            gdi32::DeleteObject(ctx, bmp);
            gdi32::DeleteDC(ctx, hdc);
        },
    );
}

/// The probe's wmf_and_cache_dc(), WMF half: a pen or font selected into a WMF DC is deleted at
/// once (Wine: METADC_SelectObject is client side and takes no selcount; "wmf pen type after
/// delete 0", "wmf font type after delete 0").
#[test]
fn wmf_dc_selection_does_not_defer_delete() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::wmf_dc_selection_does_not_defer_delete"),
        || {
            let ctx = &mut setup();
            let mdc = gdi32::CreateMetaFileA(ctx, 0);
            assert!(!mdc.is_null());
            let pen = obj(gdi32::CreatePen(ctx, 0, 1, COLORREF::from_rgb(1, 2, 3)).to_raw());
            let font = gdi32::CreateFontA(ctx, 12, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, 0);
            gdi32::SelectObject(ctx, mdc, pen);
            gdi32::SelectObject(ctx, mdc, font);
            assert!(
                gdi32::DeleteObject(ctx, pen),
                "wmf pen delete while selected"
            );
            assert_eq!(
                gdi32::GetObjectType(ctx, pen),
                0,
                "wmf pen type after delete"
            );
            assert!(
                gdi32::DeleteObject(ctx, font),
                "wmf font delete while selected"
            );
            assert_eq!(
                gdi32::GetObjectType(ctx, font),
                0,
                "wmf font type after delete"
            );
            let hmf = gdi32::CloseMetaFile(ctx, mdc);
            assert!(gdi32::DeleteMetaFile(ctx, hmf));
        },
    );
}

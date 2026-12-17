//! GetCurrentObject's palette and extended pen. Ported from Wine's dlls/gdi32/tests/gdiobj.c
//! test_GetCurrentObject (OBJ_PAL is the palette SelectPalette selected; OBJ_EXTPEN the pen)
//! and bitmap.c test_mono_bitmap's GetCurrentObject(hdc, OBJ_PAL) on a new DC (the stock
//! DEFAULT_PALETTE: dlls/win32u/dc.c set_initial_dc_state).

use crate::gdi32::{self, GetStockObjectArg, HDC};

const OBJ_PEN: u32 = 1;
const OBJ_PAL: u32 = 5;
const OBJ_EXTPEN: u32 = 11;

#[test]
fn current_palette_and_extpen() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::current_palette_and_extpen"),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let stock = gdi32::GetStockObject(ctx, Ok(GetStockObjectArg::DEFAULT_PALETTE));
            assert_eq!(gdi32::GetCurrentObject(ctx, hdc, OBJ_PAL), stock);

            let hpal = gdi32::CreateHalftonePalette(ctx, hdc);
            assert!(!hpal.is_null());
            gdi32::SelectPalette(ctx, hdc, hpal, false);
            assert_eq!(gdi32::GetCurrentObject(ctx, hdc, OBJ_PAL), hpal);

            assert_eq!(
                gdi32::GetCurrentObject(ctx, hdc, OBJ_EXTPEN),
                gdi32::GetCurrentObject(ctx, hdc, OBJ_PEN)
            );
            assert!(gdi32::GetCurrentObject(ctx, HDC::from_raw(0xdead), OBJ_PAL).is_null());
        },
    );
}

/// The default palette is a stock object however it is first made: here a new DC's OBJ_PAL
/// before any GetStockObject, then DeleteObject (TRUE, kept: Wine's system objects,
/// gdiobj.c test_GetCurrentObject deletes nothing stock). A WMF DC's OBJ_PAL is NULL (issue
/// 1861; Wine's metafile DCs have no DC attributes for NtGdiGetDCObject).
#[test]
fn default_palette_stock_and_wmf_palette() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::default_palette_stock_and_wmf_palette"),
        || {
            let mut ctx = crate::test_util::context_of(4 << 20);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
            crate::kernel32::mappings().set_limit(4 << 20);
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let pal = gdi32::GetCurrentObject(ctx, hdc, OBJ_PAL);
            assert!(!pal.is_null());
            assert!(gdi32::DeleteObject(ctx, pal));
            assert_eq!(
                gdi32::GetStockObject(ctx, Ok(GetStockObjectArg::DEFAULT_PALETTE)),
                pal
            );
            assert_eq!(gdi32::GetCurrentObject(ctx, hdc, OBJ_PAL), pal);
            assert_eq!(gdi32::GetPaletteEntries(ctx, pal, 0, 1, 0x3f_0000), 1);

            let wmf = gdi32::CreateMetaFileA(ctx, 0);
            assert!(!wmf.is_null());
            assert!(gdi32::GetCurrentObject(ctx, wmf, OBJ_PAL).is_null());
        },
    );
}

/// gdiobj.c test_gdi_selectobject 55-63: SelectObject(hdc, NULL) is NULL and leaves the DC; the
/// first pen selection answers the DC's pen, the stock BLACK_PEN (dlls/win32u/dc.c
/// set_initial_dc_state), as GetCurrentObject(OBJ_PEN) does.
#[test]
fn new_dc_pen_is_black_pen() {
    crate::test_util::in_own_process(concat!(module_path!(), "::new_dc_pen_is_black_pen"), || {
        let mut ctx = crate::test_util::context_of(4 << 20);
        let ctx = &mut ctx;
        let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let black = gdi32::GetStockObject(ctx, Ok(GetStockObjectArg::BLACK_PEN));
        assert_eq!(gdi32::GetCurrentObject(ctx, hdc, OBJ_PEN), black);
        assert_eq!(gdi32::GetCurrentObject(ctx, hdc, OBJ_EXTPEN), black);
        assert!(gdi32::SelectObject(ctx, hdc, gdi32::HGDIOBJ::null()).is_null());
        let white = gdi32::GetStockObject(ctx, Ok(GetStockObjectArg::WHITE_PEN));
        assert_eq!(gdi32::SelectObject(ctx, hdc, white), black);
        assert_eq!(gdi32::SelectObject(ctx, hdc, black), white);
    });
}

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

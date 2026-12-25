// provenance: clean
//! Unit tests for gdi32 DC error codes and CreateDCW(NULL, "display") rejection (A5-03).

use crate::{
    gdi32::{
        CreateDCW, DeleteDC, GetTextCharacterExtra, HDC, SaveDC, SetBkMode, SetTextCharacterExtra,
    },
    kernel32::{GetLastError, set_last_error},
};

#[test]
fn invalid_dc_last_errors_and_create_dc_null_driver_display() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;
    let bad = HDC::from_raw(0xdead_beef);

    // GetTextCharacterExtra leaves LastError untouched; SetTextCharacterExtra sets 87.
    set_last_error(0xdead_beef);
    assert_eq!(GetTextCharacterExtra(ctx, bad), 0x8000_0000u32 as i32);
    assert_eq!(GetLastError(ctx), 0xdead_beef);

    set_last_error(0xdead_beef);
    assert_eq!(SetTextCharacterExtra(ctx, bad, 12), 0x8000_0000u32 as i32);
    assert_eq!(GetLastError(ctx), 87); // ERROR_INVALID_PARAMETER

    // SetBkMode and SaveDC set ERROR_INVALID_HANDLE (6) on invalid DC.
    set_last_error(0xdead_beef);
    assert_eq!(SetBkMode(ctx, bad, 2), 0); // OPAQUE
    assert_eq!(GetLastError(ctx), 6);

    set_last_error(0xdead_beef);
    assert_eq!(SaveDC(ctx, bad), 0);
    assert_eq!(GetLastError(ctx), 6);

    // CreateDCW(NULL, L"display") fails, whereas CreateDCW(L"display", NULL) succeeds.
    let disp = 0x2000u32;
    for (i, c) in "display\0".encode_utf16().enumerate() {
        ctx.memory.write::<u16>(disp + (i as u32) * 2, c);
    }
    assert!(CreateDCW(ctx, 0, disp, 0, 0).is_null());
    let dc = CreateDCW(ctx, disp, 0, 0, 0);
    assert!(!dc.is_null());
    assert!(DeleteDC(ctx, dc));
}

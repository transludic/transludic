// provenance: clean
//! Unit tests for gdi32!ResetDCA / ResetDCW (A5-21).

use crate::{
    gdi32::{
        CloseEnhMetaFile, CloseMetaFile, CreateCompatibleDC, CreateDCA, CreateEnhMetaFileA,
        CreateMetaFileA, DeleteDC, DeleteEnhMetaFile, DeleteMetaFile, HDC, ResetDCA, ResetDCW,
    },
    kernel32::{GetLastError, set_last_error},
};

#[test]
fn reset_dc_validates_handle_and_wmf_and_returns_hdc() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    // Invalid DC fails with ERROR_INVALID_HANDLE.
    set_last_error(0xdead_beef);
    assert!(ResetDCA(ctx, HDC::from_raw(0xdead), 0).is_null());
    assert_eq!(GetLastError(ctx), 6);

    // Display DC succeeds.
    crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"DISPLAY\0");
    let disp = CreateDCA(ctx, 0x2000, 0, 0, 0);
    assert_eq!(ResetDCA(ctx, disp, 0), disp);
    assert_eq!(ResetDCW(ctx, disp, 0x2100), disp);
    assert!(DeleteDC(ctx, disp));

    // Memory DC succeeds.
    let mem = CreateCompatibleDC(ctx, HDC::null());
    assert_eq!(ResetDCA(ctx, mem, 0), mem);
    assert!(DeleteDC(ctx, mem));

    // EMF DC succeeds; WMF DC fails.
    let emf = CreateEnhMetaFileA(ctx, HDC::null(), 0, 0, 0);
    assert_eq!(ResetDCA(ctx, emf, 0), emf);
    let hemf = CloseEnhMetaFile(ctx, emf);
    assert!(DeleteEnhMetaFile(ctx, hemf));

    let wmf = CreateMetaFileA(ctx, 0);
    set_last_error(0xdead_beef);
    assert!(ResetDCA(ctx, wmf, 0).is_null());
    assert_eq!(GetLastError(ctx), 6);
    let hwmf = CloseMetaFile(ctx, wmf);
    assert!(DeleteMetaFile(ctx, hwmf));
}

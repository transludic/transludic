// provenance: clean
//! Unit tests for CreateCompatibleDC handle and WMF validation (A5-04).

use crate::gdi32::{
    CloseEnhMetaFile, CloseMetaFile, CreateCompatibleDC, CreateEnhMetaFileA, CreateMetaFileA,
    DeleteDC, DeleteEnhMetaFile, DeleteMetaFile, HDC,
};

#[test]
fn create_compatible_dc_rejects_deleted_invalid_and_wmf_dcs() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    // NULL succeeds.
    let dc = CreateCompatibleDC(ctx, HDC::null());
    assert!(!dc.is_null());

    // Live memory DC succeeds.
    let dc2 = CreateCompatibleDC(ctx, dc);
    assert!(!dc2.is_null());
    assert!(DeleteDC(ctx, dc2));

    // Deleted DC fails.
    assert!(DeleteDC(ctx, dc));
    assert!(CreateCompatibleDC(ctx, dc).is_null());
    assert!(CreateCompatibleDC(ctx, HDC::from_raw(0xdead_beef)).is_null());

    // EMF DC succeeds.
    let emf_dc = CreateEnhMetaFileA(ctx, HDC::null(), 0, 0, 0);
    assert!(!emf_dc.is_null());
    let from_emf = CreateCompatibleDC(ctx, emf_dc);
    assert!(!from_emf.is_null());
    assert!(DeleteDC(ctx, from_emf));
    let hemf = CloseEnhMetaFile(ctx, emf_dc);
    assert!(DeleteEnhMetaFile(ctx, hemf));

    // WMF DC fails.
    let wmf_dc = CreateMetaFileA(ctx, 0);
    assert!(!wmf_dc.is_null());
    assert!(CreateCompatibleDC(ctx, wmf_dc).is_null());
    let hwmf = CloseMetaFile(ctx, wmf_dc);
    assert!(DeleteMetaFile(ctx, hwmf));
}

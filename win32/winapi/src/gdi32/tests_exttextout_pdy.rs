// provenance: clean
//! Unit tests for ExtTextOutA/W rejecting ETO_PDY with NULL lpDx (A5-05).

use crate::gdi32::{
    CloseEnhMetaFile, CreateCompatibleDC, CreateEnhMetaFileA, DeleteDC, DeleteEnhMetaFile,
    ExtTextOutA, ExtTextOutW, HDC,
};

const ETO_PDY: u32 = 0x2000;

#[test]
fn ext_text_out_rejects_eto_pdy_with_null_lpdx() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    crate::guest::write_bytes(&mut ctx.memory, 0x2000, b"hi\0");
    ctx.memory
        .write::<[u16; 3]>(0x2100, [b'h' as u16, b'i' as u16, 0]);
    ctx.memory.write::<[i32; 4]>(0x2200, [8, 1, 8, 1]); // dx, dy pairs

    let dc = CreateCompatibleDC(ctx, HDC::null());
    assert!(!ExtTextOutA(ctx, dc, 0, 0, ETO_PDY, 0, 0x2000, 2, 0));
    assert!(!ExtTextOutW(ctx, dc, 0, 0, ETO_PDY, 0, 0x2100, 2, 0));
    assert!(ExtTextOutA(ctx, dc, 0, 0, ETO_PDY, 0, 0x2000, 2, 0x2200));
    assert!(ExtTextOutW(ctx, dc, 0, 0, ETO_PDY, 0, 0x2100, 2, 0x2200));
    assert!(DeleteDC(ctx, dc));

    let emf = CreateEnhMetaFileA(ctx, HDC::null(), 0, 0, 0);
    assert!(!ExtTextOutA(ctx, emf, 0, 0, ETO_PDY, 0, 0x2000, 2, 0));
    assert!(ExtTextOutA(ctx, emf, 0, 0, ETO_PDY, 0, 0x2000, 2, 0x2200));
    let hemf = CloseEnhMetaFile(ctx, emf);
    assert!(DeleteEnhMetaFile(ctx, hemf));
}

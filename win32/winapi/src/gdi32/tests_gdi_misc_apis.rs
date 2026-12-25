use crate::gdi32::{
    CombineRgn, CreateCompatibleDC, CreateRectRgn, DeleteDC, DeleteObject, GetColorAdjustment, HDC,
    HGDIOBJ, PtInRegion, RestoreDC, SaveDC, SetColorAdjustment, SetMapperFlags,
};

#[test]
fn pt_in_region_mapper_flags_and_color_adjustment() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    // PtInRegion: invalid handle, simple rect, complex combined region, boundary exclusivity.
    assert!(!PtInRegion(ctx, HGDIOBJ::null(), 5, 5));
    let r1 = CreateRectRgn(ctx, 10, 20, 30, 40);
    let r2 = CreateRectRgn(ctx, 50, 60, 70, 80);
    assert!(PtInRegion(ctx, r1, 10, 20));
    assert!(PtInRegion(ctx, r1, 29, 39));
    assert!(!PtInRegion(ctx, r1, 30, 20)); // right edge exclusive
    assert!(!PtInRegion(ctx, r1, 10, 40)); // bottom edge exclusive
    assert!(!PtInRegion(ctx, r1, 55, 65));

    let combined = CreateRectRgn(ctx, 0, 0, 0, 0);
    assert_eq!(CombineRgn(ctx, combined, r1, r2, 2), 3); // RGN_OR -> COMPLEXREGION
    assert!(PtInRegion(ctx, combined, 15, 25));
    assert!(PtInRegion(ctx, combined, 55, 65));
    assert!(!PtInRegion(ctx, combined, 40, 50));
    DeleteObject(ctx, r1);
    DeleteObject(ctx, r2);
    DeleteObject(ctx, combined);

    // SetMapperFlags: invalid DC -> GDI_ERROR; valid DC stores & returns previous; SaveDC/RestoreDC.
    assert_eq!(SetMapperFlags(ctx, HDC::null(), 1), 0xffff_ffff);
    let dc = CreateCompatibleDC(ctx, HDC::null());
    assert_eq!(SetMapperFlags(ctx, dc, 1), 0);
    assert_eq!(SetMapperFlags(ctx, dc, 0), 1);
    assert_eq!(SetMapperFlags(ctx, dc, 1), 0);
    let lvl = SaveDC(ctx, dc);
    assert_eq!(SetMapperFlags(ctx, dc, 0), 1);
    assert!(RestoreDC(ctx, dc, lvl));
    assert_eq!(SetMapperFlags(ctx, dc, 0), 1);

    // SetColorAdjustment / GetColorAdjustment
    let ca_addr = 0x2000;
    assert!(!GetColorAdjustment(ctx, HDC::null(), ca_addr));
    assert!(!GetColorAdjustment(ctx, dc, 0));
    assert!(GetColorAdjustment(ctx, dc, ca_addr));
    assert_eq!(ctx.memory.read::<u16>(ca_addr), 24);
    assert_eq!(ctx.memory.read::<u16>(ca_addr + 6), 10000); // caRedGamma

    // Reject wrong caSize.
    ctx.memory.write::<u16>(ca_addr, 20);
    assert!(!SetColorAdjustment(ctx, dc, ca_addr));

    // Set custom values, check SaveDC/RestoreDC round-trip.
    ctx.memory.write::<u16>(ca_addr, 24);
    ctx.memory.write::<u16>(ca_addr + 6, 12500);
    assert!(SetColorAdjustment(ctx, dc, ca_addr));
    let lvl2 = SaveDC(ctx, dc);
    ctx.memory.write::<u16>(ca_addr + 6, 8000);
    assert!(SetColorAdjustment(ctx, dc, ca_addr));
    assert!(RestoreDC(ctx, dc, lvl2));
    let out_addr = 0x2100;
    assert!(GetColorAdjustment(ctx, dc, out_addr));
    assert_eq!(ctx.memory.read::<u16>(out_addr + 6), 12500);

    DeleteDC(ctx, dc);
}

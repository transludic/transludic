// provenance: clean
//! Unit tests for EqualRgn, GetRandomRgn, SetMetaRgn, and GetMetaRgn (A5-20).

use crate::{
    Ptr, RECT,
    gdi32::{
        CombineRgn, CreateCompatibleDC, CreateRectRgn, DeleteDC, DeleteObject, EqualRgn,
        GetClipBox, GetMetaRgn, GetRandomRgn, GetRgnBox, HDC, HGDIOBJ, IntersectClipRect,
        RestoreDC, SaveDC, SetMetaRgn,
    },
};

#[test]
fn equal_rgn_compares_canonical_regions_and_rejects_invalid_handles() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    let r1 = CreateRectRgn(ctx, 10, 20, 50, 60);
    let r2 = CreateRectRgn(ctx, 50, 60, 10, 20); // unordered, same canonical rect
    let r3 = CreateRectRgn(ctx, 10, 20, 30, 60);
    let r4 = CreateRectRgn(ctx, 30, 20, 50, 60);
    let union = CreateRectRgn(ctx, 0, 0, 0, 0);
    CombineRgn(ctx, union, r3, r4, 2); // RGN_OR coalesces into (10,20,50,60)

    assert!(EqualRgn(ctx, r1, r2));
    assert!(EqualRgn(ctx, r1, union));
    assert!(!EqualRgn(ctx, r1, r3));

    let e1 = CreateRectRgn(ctx, 0, 0, 0, 0);
    let e2 = CreateRectRgn(ctx, 5, 5, 5, 5);
    assert!(EqualRgn(ctx, e1, e2));
    assert!(!EqualRgn(ctx, e1, r1));

    assert!(!EqualRgn(ctx, HGDIOBJ::null(), r1));
    assert!(!EqualRgn(ctx, r1, HGDIOBJ::null()));

    for h in [r1, r2, r3, r4, union, e1, e2] {
        assert!(DeleteObject(ctx, h));
    }
}

#[test]
fn get_random_rgn_and_set_meta_rgn_lifecycle() {
    let mut ctx = crate::test_util::context();
    let ctx = &mut ctx;

    let hdc = CreateCompatibleDC(ctx, HDC::null());
    let out = CreateRectRgn(ctx, 0, 0, 0, 0);
    let rc_ptr = || Ptr::<RECT>::new(0x2000);

    // Initially no clip, meta, or api region.
    assert_eq!(GetRandomRgn(ctx, hdc, out, 1), 0);
    assert_eq!(GetRandomRgn(ctx, hdc, HGDIOBJ::null(), 1), 0);
    assert_eq!(GetRandomRgn(ctx, hdc, out, 2), 0);
    assert_eq!(GetRandomRgn(ctx, hdc, out, 3), 0);
    assert_eq!(GetRandomRgn(ctx, hdc, out, 99), -1);
    assert_eq!(GetRandomRgn(ctx, HDC::null(), out, 1), -1);

    // SYSRGN (4) on a memory DC returns its 1x1 default bitmap rect.
    assert_eq!(GetRandomRgn(ctx, hdc, out, 4), 1);
    assert_ne!(GetRgnBox(ctx, out, rc_ptr()), 0);
    assert_eq!(
        rc_ptr().read(&ctx.memory),
        Some(RECT {
            left: 0,
            top: 0,
            right: 1,
            bottom: 1,
        })
    );

    // Set clip region (20,20)-(80,80).
    assert_ne!(IntersectClipRect(ctx, hdc, 20, 20, 80, 80), 0);
    assert_eq!(GetRandomRgn(ctx, hdc, out, 1), 1);
    assert_eq!(GetRandomRgn(ctx, hdc, HGDIOBJ::null(), 1), -1);
    GetRgnBox(ctx, out, rc_ptr());
    assert_eq!(
        rc_ptr().read(&ctx.memory),
        Some(RECT {
            left: 20,
            top: 20,
            right: 80,
            bottom: 80,
        })
    );
    assert_eq!(GetRandomRgn(ctx, hdc, out, 2), 0);
    assert_eq!(GetRandomRgn(ctx, hdc, out, 3), 1);

    // Move clip to meta via SetMetaRgn.
    let saved = SaveDC(ctx, hdc);
    assert!(saved > 0);
    assert_eq!(SetMetaRgn(ctx, hdc), 2); // SIMPLEREGION
    assert_eq!(GetRandomRgn(ctx, hdc, out, 1), 0);
    assert_eq!(GetRandomRgn(ctx, hdc, out, 2), 1);
    assert_eq!(GetMetaRgn(ctx, hdc, out), 1);
    GetRgnBox(ctx, out, rc_ptr());
    assert_eq!(
        rc_ptr().read(&ctx.memory),
        Some(RECT {
            left: 20,
            top: 20,
            right: 80,
            bottom: 80,
        })
    );
    assert_eq!(GetRandomRgn(ctx, hdc, out, 3), 1);

    // Set a second clip (10,30)-(70,90): APIRGN is intersection (20,30)-(70,80).
    assert_ne!(IntersectClipRect(ctx, hdc, 10, 30, 70, 90), 0);
    assert_eq!(GetRandomRgn(ctx, hdc, out, 3), 1);
    GetRgnBox(ctx, out, rc_ptr());
    assert_eq!(
        rc_ptr().read(&ctx.memory),
        Some(RECT {
            left: 20,
            top: 30,
            right: 70,
            bottom: 80,
        })
    );

    // RestoreDC restores both clip and meta to pre-SetMetaRgn state.
    assert!(RestoreDC(ctx, hdc, saved));
    assert_eq!(GetRandomRgn(ctx, hdc, out, 1), 1);
    assert_eq!(GetRandomRgn(ctx, hdc, out, 2), 0);
    assert_ne!(GetClipBox(ctx, hdc, rc_ptr()), 0);

    assert!(DeleteObject(ctx, out));
    assert!(DeleteDC(ctx, hdc));
}

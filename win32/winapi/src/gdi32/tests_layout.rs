// SPDX-License-Identifier: Apache-2.0
//! SetLayout/GetLayout. Expected values are Wine's: dlls/gdi32/tests/mapping.c test_setlayout
//! (the mirrored mapping and clipping, GetDCOrgEx's origin; GetTransform and GetRandomRgn aren't exported here, so
//! their checks are left out as Wine's test skips them), dc.c test_boundsrect's LAYOUT_RTL part
//! (lines 1060-1085) and metafile.c test_mf_SetLayout (MF_SETLAYOUT_BITS).
// provenance: wine-data dlls/gdi32/tests/mapping.c, dc.c, metafile.c (ported checks: attribution only)
use runtime::Context;

use crate::{
    Ptr, RECT,
    gdi32::{self, GetDeviceCapsArg, HDC, HGDIOBJ},
};

const LAYOUT_LTR: u32 = 0;
const LAYOUT_RTL: u32 = 1;
const LAYOUT_BITMAPORIENTATIONPRESERVED: u32 = 8;
const NOMIRRORBITMAP: u32 = 0x8000_0000;
const GDI_ERROR: u32 = 0xffff_ffff;
const MM_TEXT: i32 = 1;
const MM_LOMETRIC: i32 = 2;
const MM_ANISOTROPIC: i32 = 8;
const R: u32 = 0x2400;
const PT: u32 = 0x2500;
const OUT: u32 = 0x3e_0000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn rect(ctx: &Context) -> (i32, i32, i32, i32) {
    let r = Ptr::<RECT>::new(R).read(&ctx.memory).unwrap();
    (r.left, r.top, r.right, r.bottom)
}

fn set_rect(ctx: &mut Context, (left, top, right, bottom): (i32, i32, i32, i32)) -> Ptr<RECT> {
    let p = Ptr::<RECT>::new(R);
    p.write(
        &mut ctx.memory,
        RECT {
            left,
            top,
            right,
            bottom,
        },
    )
    .unwrap();
    p
}

fn pair(ctx: &mut Context, f: fn(&mut Context, HDC, u32) -> bool, hdc: HDC) -> (i32, i32) {
    assert!(f(ctx, hdc, PT));
    let [x, y] = ctx.memory.read::<[i32; 2]>(PT);
    (x, y)
}

/// mapping.c expect_LPtoDP: (1000, 1000) through LPtoDP.
fn lp_to_dp(ctx: &mut Context, hdc: HDC) -> (i32, i32) {
    ctx.memory.write::<[i32; 2]>(PT, [1000, 1000]);
    assert!(gdi32::LPtoDP(ctx, hdc, PT, 1));
    let [x, y] = ctx.memory.read::<[i32; 2]>(PT);
    (x, y)
}

/// mapping.c rough_match: within 0.5%.
fn rough(got: i32, expected: i32) -> bool {
    gdi32::muldiv(got - expected, 1000, expected).abs() <= 5
}

fn clip_rgn_box(ctx: &mut Context, hdc: HDC, hrgn: HGDIOBJ) -> (i32, i32, i32, i32) {
    assert_eq!(gdi32::GetClipRgn(ctx, hdc, hrgn), 1);
    gdi32::GetRgnBox(ctx, hrgn, Ptr::new(R));
    rect(ctx)
}

fn clip_box(ctx: &mut Context, hdc: HDC) -> (i32, i32, i32, i32) {
    gdi32::GetClipBox(ctx, hdc, Ptr::new(R));
    rect(ctx)
}

#[test]
fn set_layout_mirrors_mapping_and_clipping() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_layout_mirrors_mapping_and_clipping"),
        || set_layout_body(&mut setup()),
    );
}

fn set_layout_body(ctx: &mut Context) {
    let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let bitmap = gdi32::CreateCompatibleBitmap(ctx, hdc, 100, 100);
    gdi32::SelectObject(ctx, hdc, bitmap);
    let caps = |ctx: &mut Context, a| gdi32::GetDeviceCaps(ctx, hdc, Ok(a));
    let size_cx = caps(ctx, GetDeviceCapsArg::HORZSIZE);
    let size_cy = caps(ctx, GetDeviceCapsArg::VERTSIZE);
    let res_x = caps(ctx, GetDeviceCapsArg::HORZRES);
    let res_y = caps(ctx, GetDeviceCapsArg::VERTRES);

    assert_eq!(gdi32::GetMapMode(ctx, hdc), MM_TEXT);
    assert_eq!(lp_to_dp(ctx, hdc), (1000, 1000));

    assert_eq!(gdi32::SetLayout(ctx, hdc, LAYOUT_RTL), LAYOUT_LTR);
    assert_eq!(gdi32::GetMapMode(ctx, hdc), MM_ANISOTROPIC);
    assert_eq!(gdi32::GetLayout(ctx, hdc), LAYOUT_RTL);
    assert_eq!(pair(ctx, gdi32::GetViewportExtEx, hdc), (1, 1));
    assert_eq!(pair(ctx, gdi32::GetWindowExtEx, hdc), (1, 1));
    assert_eq!(lp_to_dp(ctx, hdc), (-1000 + 99, 1000));
    assert_eq!(pair(ctx, gdi32::GetViewportOrgEx, hdc), (0, 0));
    assert_eq!(pair(ctx, gdi32::GetWindowOrgEx, hdc), (0, 0));
    // mapping.c 295: a memory DC's origin (its vis_rect's top-left).
    assert_eq!(pair(ctx, gdi32::GetDCOrgEx, hdc), (0, 0));

    let hrgn = gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
    gdi32::IntersectClipRect(ctx, hdc, 10, 10, 20, 20);
    assert_eq!(clip_rgn_box(ctx, hdc, hrgn), (10, 10, 20, 20));
    gdi32::SetLayout(ctx, hdc, LAYOUT_LTR);
    assert_eq!(clip_rgn_box(ctx, hdc, hrgn), (80, 10, 90, 20));
    assert_eq!(clip_box(ctx, hdc), (80, 10, 90, 20));
    gdi32::IntersectClipRect(ctx, hdc, 80, 10, 85, 20);
    gdi32::SetLayout(ctx, hdc, LAYOUT_RTL);
    assert_eq!(clip_rgn_box(ctx, hdc, hrgn), (15, 10, 20, 20));
    assert_eq!(clip_box(ctx, hdc), (15, 10, 20, 20));
    gdi32::SetRectRgn(ctx, hrgn, 60, 10, 80, 20);
    gdi32::SetLayout(ctx, hdc, LAYOUT_LTR);
    gdi32::ExtSelectClipRgn(ctx, hdc, hrgn, 2); // RGN_OR
    gdi32::SetLayout(ctx, hdc, LAYOUT_RTL);
    assert_eq!(clip_rgn_box(ctx, hdc, hrgn), (15, 10, 40, 20));
    assert_eq!(clip_box(ctx, hdc), (15, 10, 40, 20));

    // OffsetClipRgn mirrors too.
    gdi32::OffsetClipRgn(ctx, hdc, 5, 5);
    assert_eq!(clip_rgn_box(ctx, hdc, hrgn), (20, 15, 45, 25));

    // A mode set under RTL brings its extents, but the mode stays MM_ANISOTROPIC.
    gdi32::SetMapMode(ctx, hdc, MM_LOMETRIC);
    assert_eq!(gdi32::GetMapMode(ctx, hdc), MM_ANISOTROPIC);
    assert_eq!(pair(ctx, gdi32::GetViewportExtEx, hdc), (res_x, -res_y));
    let (wx, wy) = pair(ctx, gdi32::GetWindowExtEx, hdc);
    assert!(rough(wx, size_cx * 10), "window ext x {wx}");
    assert!(rough(wy, size_cy * 10), "window ext y {wy}");
    let (x, y) = lp_to_dp(ctx, hdc);
    assert!(
        rough(x, -gdi32::muldiv(1000 / 10, res_x, size_cx) + 99),
        "x {x}"
    );
    assert!(rough(y, -gdi32::muldiv(1000 / 10, res_y, size_cy)), "y {y}");

    gdi32::SetMapMode(ctx, hdc, MM_TEXT);
    assert_eq!(gdi32::GetMapMode(ctx, hdc), MM_ANISOTROPIC);
    gdi32::SetLayout(ctx, hdc, LAYOUT_LTR);
    assert_eq!(gdi32::GetMapMode(ctx, hdc), MM_ANISOTROPIC);
    gdi32::SetMapMode(ctx, hdc, MM_TEXT);
    assert_eq!(gdi32::GetMapMode(ctx, hdc), MM_TEXT);

    // An unknown DC: GDI_ERROR both ways.
    assert_eq!(gdi32::GetLayout(ctx, HDC::null()), GDI_ERROR);
    assert_eq!(gdi32::SetLayout(ctx, HDC::null(), LAYOUT_RTL), GDI_ERROR);
    gdi32::DeleteDC(ctx, hdc);
}

/// dc.c test_boundsrect lines 1039-1085: bounds kept in device units read back through the
/// mirrored mapping.
#[test]
fn bounds_rect_under_rtl() {
    crate::test_util::in_own_process(concat!(module_path!(), "::bounds_rect_under_rtl"), || {
        let ctx = &mut setup();
        let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let bmp = gdi32::CreateCompatibleBitmap(ctx, hdc, 200, 200);
        gdi32::SelectObject(ctx, hdc, bmp);
        let get = |ctx: &mut Context| {
            let ret = gdi32::GetBoundsRect(ctx, hdc, Ptr::new(R), 0);
            (ret, rect(ctx))
        };
        gdi32::SetMapMode(ctx, hdc, MM_ANISOTROPIC);
        gdi32::SetViewportExtEx(ctx, hdc, 2, 2, 0);
        gdi32::SetViewportOrgEx(ctx, hdc, 20, 30, 0);
        let r = set_rect(ctx, (10, 20, 40, 50));
        gdi32::SetBoundsRect(ctx, hdc, r, gdi32::DCB_SET);
        gdi32::SetMapMode(ctx, hdc, MM_TEXT);
        gdi32::SetViewportOrgEx(ctx, hdc, 0, 0, 0);
        assert_eq!(get(ctx), (gdi32::DCB_SET, (40, 70, 100, 130)));

        gdi32::SetLayout(ctx, hdc, LAYOUT_RTL);
        assert_eq!(get(ctx), (gdi32::DCB_SET, (159, 70, 99, 130)));
        let r = set_rect(ctx, (50, 25, 30, 35));
        assert_eq!(
            gdi32::SetBoundsRect(ctx, hdc, r, gdi32::DCB_SET),
            gdi32::DCB_SET | gdi32::DCB_DISABLE
        );
        assert_eq!(get(ctx), (gdi32::DCB_SET, (50, 25, 30, 35)));

        gdi32::SetLayout(ctx, hdc, LAYOUT_LTR);
        assert_eq!(get(ctx), (gdi32::DCB_SET, (149, 25, 169, 35)));
    });
}

/// metafile.c test_mf_SetLayout: a WMF DC records META_SETLAYOUT and answers TRUE; GetLayout on
/// it is GDI_ERROR.
#[test]
fn wmf_set_layout_records() {
    crate::test_util::in_own_process(concat!(module_path!(), "::wmf_set_layout_records"), || {
        let ctx = &mut setup();
        let mf = gdi32::CreateMetaFileW(ctx, 0);
        assert!(!mf.is_null());
        for l in [
            LAYOUT_LTR,
            LAYOUT_RTL,
            LAYOUT_BITMAPORIENTATIONPRESERVED,
            NOMIRRORBITMAP,
            LAYOUT_RTL | LAYOUT_BITMAPORIENTATIONPRESERVED,
            LAYOUT_RTL | NOMIRRORBITMAP,
        ] {
            assert_eq!(gdi32::SetLayout(ctx, mf, l), LAYOUT_RTL, "{l:#x}");
            assert_eq!(gdi32::GetLayout(ctx, mf), GDI_ERROR, "{l:#x}");
        }
        let hmf = gdi32::CloseMetaFile(ctx, mf);
        assert!(!hmf.is_null());
        const MF_SETLAYOUT_BITS: [u8; 84] = [
            0x01, 0x00, 0x09, 0x00, 0x00, 0x03, 0x2a, 0x00, 0x00, 0x00, 0x00, 0x00, 0x05, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x49, 0x01, 0x00, 0x00, 0x00, 0x00,
            0x05, 0x00, 0x00, 0x00, 0x49, 0x01, 0x01, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00,
            0x49, 0x01, 0x08, 0x00, 0x00, 0x00, 0x05, 0x00, 0x00, 0x00, 0x49, 0x01, 0x00, 0x00,
            0x00, 0x80, 0x05, 0x00, 0x00, 0x00, 0x49, 0x01, 0x09, 0x00, 0x00, 0x00, 0x05, 0x00,
            0x00, 0x00, 0x49, 0x01, 0x01, 0x00, 0x00, 0x80, 0x03, 0x00, 0x00, 0x00, 0x00, 0x00,
        ];
        let n = gdi32::GetMetaFileBitsEx(ctx, hmf, 0, 0);
        assert_eq!(gdi32::GetMetaFileBitsEx(ctx, hmf, n, OUT), n);
        let bits = crate::guest::bytes(&ctx.memory, OUT, n as usize)
            .unwrap()
            .to_vec();
        assert_eq!(bits, MF_SETLAYOUT_BITS);
    });
}

/// Wine: dlls/gdi32/dc.c GetDCOrgEx: FALSE without a point or for an unknown DC (get_dc_attr).
#[test]
fn dc_org_rejects_null_point_and_unknown_dc() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::dc_org_rejects_null_point_and_unknown_dc"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            assert!(!gdi32::GetDCOrgEx(ctx, hdc, 0));
            assert!(gdi32::DeleteDC(ctx, hdc));
            assert!(!gdi32::GetDCOrgEx(ctx, hdc, PT));

            // Wine dlls/gdi32/dc.c GetDCOrgEx -> get_dc_attr: a WMF DC's handle type isn't
            // NTGDI_OBJ_DC, so FALSE with ERROR_INVALID_HANDLE; an EMF DC is a DC, (0, 0).
            let wmf = gdi32::CreateMetaFileA(ctx, 0);
            assert!(!wmf.is_null());
            crate::kernel32::set_last_error(0);
            assert!(!gdi32::GetDCOrgEx(ctx, wmf, PT));
            assert_eq!(crate::kernel32::last_error(), 6);
            let emf = gdi32::CreateEnhMetaFileA(ctx, HDC::null(), 0, 0, 0);
            assert!(!emf.is_null());
            ctx.memory.write::<[i32; 2]>(PT, [7, 7]);
            assert!(gdi32::GetDCOrgEx(ctx, emf, PT));
            assert_eq!(ctx.memory.read::<[i32; 2]>(PT), [0, 0]);
        },
    );
}

/// Wine dlls/win32u/dibdrv/graphics.c dibdrv_Rectangle: under GM_ADVANCED the corners go to
/// dibdrv_PolyPolygon (no RTL correction; add_pen_lines_bounds: each corner's pixel, right and
/// bottom edges included), under GM_COMPATIBLE get_device_rect moves both x edges one left in
/// a right-to-left layout first. Expected: a 100-wide bitmap, RTL x' = 99 - x; GetBoundsRect
/// answers dp_to_lp of the device bounds, not reordered (dc.c NtGdiGetBoundsRect).
#[test]
fn rectangle_bounds_rtl_by_graphics_mode() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::rectangle_bounds_rtl_by_graphics_mode"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let bitmap = gdi32::CreateCompatibleBitmap(ctx, hdc, 100, 100);
            gdi32::SelectObject(ctx, hdc, bitmap);
            assert_eq!(gdi32::SetLayout(ctx, hdc, LAYOUT_RTL), LAYOUT_LTR);
            const DCB_RESET: u32 = 1;
            const DCB_ENABLE: u32 = 4;
            for (mode, want) in [(1, (19, 10, 9, 20)), (2, (20, 10, 9, 21))] {
                assert_ne!(gdi32::SetGraphicsMode(ctx, hdc, mode), 0);
                gdi32::SetBoundsRect(ctx, hdc, Ptr::new(0), DCB_ENABLE | DCB_RESET);
                assert!(gdi32::Rectangle(ctx, hdc, 10, 10, 20, 20));
                gdi32::GetBoundsRect(ctx, hdc, Ptr::new(R), DCB_RESET);
                assert_eq!(rect(ctx), want, "graphics mode {mode}");
            }
        },
    );
}

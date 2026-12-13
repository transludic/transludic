//! A DC's clip region. Checks from Wine's dlls/gdi32/tests/clipping.c (test_GetClipRgn,
//! test_memory_dc_clipping) and dc.c (test_savedc_2), on memory DCs; the rest of the expected
//! values are Wine's dlls/win32u/clipping.c results (NtGdiIntersectClipRect,
//! NtGdiExcludeClipRect, NtGdiOffsetClipRgn, NtGdiGetAppClipBox).

use runtime::Context;

use crate::{Ptr, RECT, gdi32};

const RC: u32 = 0x3f_0000;
const RGN_AND: i32 = 1;
const RGN_OR: i32 = 2;
const RGN_DIFF: i32 = 4;
const RGN_COPY: i32 = 5;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

/// The rectangles of region `h`.
fn rects(h: gdi32::HGDIOBJ) -> Vec<RECT> {
    match gdi32::lock().objects.get(h) {
        Some(gdi32::Object::Region(r)) => r.rects.clone(),
        _ => panic!("not a region"),
    }
}

/// GetClipRgn into a fresh region: (its answer, the region's bounding box).
fn clip_rgn(ctx: &mut Context, dc: gdi32::HDC) -> (i32, RECT) {
    let h = gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
    let ret = gdi32::GetClipRgn(ctx, dc, h);
    let b = match gdi32::lock().objects.get(h) {
        Some(gdi32::Object::Region(r)) => r.bounds(),
        _ => RECT::default(),
    };
    (ret, b)
}

fn clip_box(ctx: &mut Context, dc: gdi32::HDC) -> (i32, RECT) {
    let ret = gdi32::GetClipBox(ctx, dc, Ptr::new(RC));
    (ret, ctx.memory.read::<RECT>(RC))
}

/// A memory DC with a w x h bitmap selected.
fn memory_dc(ctx: &mut Context, w: i32, h: i32) -> gdi32::HDC {
    let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
    let bmp = gdi32::CreateCompatibleBitmap(ctx, dc, w, h);
    gdi32::SelectObject(ctx, dc, bmp);
    dc
}

#[test]
fn get_clip_rgn() {
    crate::test_util::in_own_process(concat!(module_path!(), "::get_clip_rgn"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let null = gdi32::HGDIOBJ::null();
        // clipping.c test_GetClipRgn (283-353), on a memory DC.
        assert_eq!(gdi32::GetClipRgn(ctx, gdi32::HDC::null(), null), -1, "284");
        let dc = memory_dc(ctx, 100, 100);
        assert_eq!(gdi32::GetClipRgn(ctx, dc, null), 0, "291");
        let hrgn = gdi32::CreateRectRgn(ctx, 100, 100, 100, 100);
        let hrgn2 = gdi32::CreateRectRgn(ctx, 1, 2, 3, 4);
        assert_eq!(gdi32::GetClipRgn(ctx, dc, hrgn2), 0, "309");
        assert_eq!(rects(hrgn2), vec![rect(1, 2, 3, 4)], "313: unchanged");
        assert_eq!(
            gdi32::SelectClipRgn(ctx, dc, hrgn),
            gdi32::NULLREGION,
            "318"
        );
        assert_eq!(gdi32::GetClipRgn(ctx, dc, null), -1, "324");
        assert_eq!(gdi32::GetClipRgn(ctx, dc, hrgn2), 1, "327");
        assert_eq!(rects(hrgn2), rects(hrgn), "330");
        assert_eq!(
            gdi32::SelectClipRgn(ctx, dc, null),
            gdi32::SIMPLEREGION,
            "335"
        );
        assert_eq!(gdi32::GetClipRgn(ctx, dc, null), 0, "339");
        let hrgn3 = gdi32::CreateRectRgn(ctx, 1, 2, 3, 4);
        assert_eq!(gdi32::GetClipRgn(ctx, dc, hrgn3), 0, "342");
        assert_eq!(rects(hrgn3), vec![rect(1, 2, 3, 4)], "345");
    });
}

#[test]
fn memory_dc_clipping() {
    crate::test_util::in_own_process(concat!(module_path!(), "::memory_dc_clipping"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // clipping.c test_memory_dc_clipping (359-435).
        let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
        let empty = gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
        let bmp = gdi32::CreateCompatibleBitmap(ctx, dc, 100, 100);
        assert_eq!(clip_rgn(ctx, dc).0, 0);
        // RGN_DIFF of an empty region from the default clip (the 1x1 bitmap).
        assert_eq!(
            gdi32::ExtSelectClipRgn(ctx, dc, empty, RGN_DIFF),
            gdi32::SIMPLEREGION
        );
        assert_eq!(clip_rgn(ctx, dc), (1, rect(0, 0, 1, 1)));
        assert_eq!(
            gdi32::ExtSelectClipRgn(ctx, dc, gdi32::HGDIOBJ::null(), RGN_COPY),
            gdi32::SIMPLEREGION
        );
        assert_eq!(clip_rgn(ctx, dc).0, 0);
        assert_eq!(
            gdi32::ExtSelectClipRgn(ctx, dc, gdi32::HGDIOBJ::null(), RGN_DIFF),
            gdi32::RGN_ERROR
        );
        assert_eq!(clip_rgn(ctx, dc).0, 0);
        gdi32::SelectObject(ctx, dc, bmp);
        assert_eq!(
            gdi32::ExtSelectClipRgn(ctx, dc, empty, RGN_DIFF),
            gdi32::SIMPLEREGION
        );
        assert_eq!(clip_rgn(ctx, dc), (1, rect(0, 0, 100, 100)));
        ctx.memory.write(RC, rect(10, 10, 20, 20));
        assert!(gdi32::RectVisible(ctx, dc, Ptr::new(RC)));
        ctx.memory.write(RC, rect(20, 20, 10, 10));
        assert!(gdi32::RectVisible(ctx, dc, Ptr::new(RC)), "put in order");
        // RGN_DIFF without a region: ERROR, the clip region kept.
        assert_eq!(
            gdi32::ExtSelectClipRgn(ctx, dc, gdi32::HGDIOBJ::null(), RGN_DIFF),
            gdi32::RGN_ERROR
        );
        assert_eq!(clip_rgn(ctx, dc), (1, rect(0, 0, 100, 100)));
    });
}

#[test]
fn intersect_exclude_offset() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::intersect_exclude_offset"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = memory_dc(ctx, 100, 100);
            // NtGdiOffsetClipRgn without a clip region: NULLREGION.
            assert_eq!(gdi32::OffsetClipRgn(ctx, dc, 5, 5), gdi32::NULLREGION);
            // NtGdiIntersectClipRect without one: the rectangle, put in order (SIMPLEREGION).
            assert_eq!(
                gdi32::IntersectClipRect(ctx, dc, 50, 60, 10, 20),
                gdi32::SIMPLEREGION
            );
            assert_eq!(clip_rgn(ctx, dc), (1, rect(10, 20, 50, 60)));
            assert_eq!(
                clip_box(ctx, dc),
                (gdi32::SIMPLEREGION, rect(10, 20, 50, 60))
            );
            // A hole in it: COMPLEXREGION, the box unchanged.
            assert_eq!(
                gdi32::ExcludeClipRect(ctx, dc, 20, 30, 30, 40),
                gdi32::COMPLEXREGION
            );
            assert_eq!(
                clip_box(ctx, dc),
                (gdi32::COMPLEXREGION, rect(10, 20, 50, 60))
            );
            assert!(!gdi32::PtVisible(ctx, dc, 25, 35), "in the hole");
            assert!(gdi32::PtVisible(ctx, dc, 15, 25));
            assert!(!gdi32::PtVisible(ctx, dc, 5, 5), "outside the clip region");
            ctx.memory.write(RC, rect(21, 31, 29, 39));
            assert!(
                !gdi32::RectVisible(ctx, dc, Ptr::new(RC)),
                "inside the hole"
            );
            ctx.memory.write(RC, rect(0, 0, 11, 21));
            assert!(
                gdi32::RectVisible(ctx, dc, Ptr::new(RC)),
                "touches a corner"
            );
            // Moved by (5, -5) (MM_TEXT: device units as given).
            assert_eq!(gdi32::OffsetClipRgn(ctx, dc, 5, -5), gdi32::COMPLEXREGION);
            assert_eq!(clip_rgn(ctx, dc), (1, rect(15, 15, 55, 55)));
            // Intersected away entirely: NULLREGION; GetClipBox NULLREGION.
            assert_eq!(
                gdi32::IntersectClipRect(ctx, dc, 80, 80, 90, 90),
                gdi32::NULLREGION
            );
            assert_eq!(clip_box(ctx, dc).0, gdi32::NULLREGION);
            // Exclude without a clip region starts from the whole surface.
            let dc2 = memory_dc(ctx, 100, 100);
            assert_eq!(
                gdi32::ExcludeClipRect(ctx, dc2, 0, 0, 100, 50),
                gdi32::SIMPLEREGION
            );
            assert_eq!(clip_rgn(ctx, dc2), (1, rect(0, 50, 100, 100)));
            // A clip region partly off the bitmap: GetClipBox is cut to it.
            let big = gdi32::CreateRectRgn(ctx, 50, 50, 200, 200);
            assert_eq!(
                gdi32::ExtSelectClipRgn(ctx, dc2, big, RGN_OR),
                gdi32::COMPLEXREGION
            );
            assert_eq!(
                clip_box(ctx, dc2),
                (gdi32::COMPLEXREGION, rect(0, 50, 100, 100))
            );
            assert_eq!(
                gdi32::ExtSelectClipRgn(ctx, dc2, big, RGN_AND),
                gdi32::SIMPLEREGION,
                "the bands merge back into one rectangle"
            );
            assert_eq!(clip_rgn(ctx, dc2), (1, rect(50, 50, 200, 200)));
            // An unknown DC or mode.
            assert_eq!(gdi32::ExtSelectClipRgn(ctx, dc2, big, 9), gdi32::RGN_ERROR);
            // NtGdiExtSelectClipRgn makes the default clip region before NtGdiCombineRgn fails:
            // a DC without one has the whole surface afterwards (issue 1432).
            let dc3 = memory_dc(ctx, 100, 100);
            assert_eq!(gdi32::ExtSelectClipRgn(ctx, dc3, big, 9), gdi32::RGN_ERROR);
            assert_eq!(
                clip_rgn(ctx, dc3),
                (1, rect(0, 0, 100, 100)),
                "unknown mode"
            );
            let dc4 = memory_dc(ctx, 100, 100);
            let gone = gdi32::CreateRectRgn(ctx, 0, 0, 10, 10);
            assert!(gdi32::DeleteObject(ctx, gone));
            assert_eq!(
                gdi32::ExtSelectClipRgn(ctx, dc4, gone, RGN_COPY),
                gdi32::RGN_ERROR
            );
            assert_eq!(
                clip_rgn(ctx, dc4),
                (1, rect(0, 0, 100, 100)),
                "not a region"
            );
            let bad = gdi32::HDC::from_raw(0x1234);
            assert_eq!(
                gdi32::IntersectClipRect(ctx, bad, 0, 0, 1, 1),
                gdi32::RGN_ERROR
            );
            assert_eq!(
                gdi32::ExcludeClipRect(ctx, bad, 0, 0, 1, 1),
                gdi32::RGN_ERROR
            );
            assert_eq!(gdi32::OffsetClipRgn(ctx, bad, 0, 0), gdi32::RGN_ERROR);
            assert_eq!(gdi32::SelectClipRgn(ctx, bad, big), gdi32::RGN_ERROR);
        },
    );
}

#[test]
fn save_restore_keep_the_clip() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::save_restore_keep_the_clip"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // dc.c test_savedc_2 (175-207), on a 100x100 memory DC.
            let dc = memory_dc(ctx, 100, 100);
            assert_eq!(
                clip_box(ctx, dc),
                (gdi32::SIMPLEREGION, rect(0, 0, 100, 100))
            );
            assert_eq!(gdi32::SaveDC(ctx, dc), 1, "181");
            assert_eq!(
                gdi32::IntersectClipRect(ctx, dc, 0, 0, 50, 50),
                gdi32::SIMPLEREGION,
                "185"
            );
            assert_eq!(clip_rgn(ctx, dc), (1, rect(0, 0, 50, 50)), "187-192");
            assert_eq!(
                clip_box(ctx, dc),
                (gdi32::SIMPLEREGION, rect(0, 0, 50, 50)),
                "194-197"
            );
            assert!(gdi32::RestoreDC(ctx, dc, 1), "199");
            assert_eq!(
                clip_box(ctx, dc),
                (gdi32::SIMPLEREGION, rect(0, 0, 100, 100)),
                "201-204"
            );
            assert_eq!(clip_rgn(ctx, dc).0, 0, "no clip region again");
            // Two levels: RestoreDC(-1) brings back the clip of the latest SaveDC.
            assert_eq!(
                gdi32::IntersectClipRect(ctx, dc, 0, 0, 80, 80),
                gdi32::SIMPLEREGION
            );
            assert_eq!(gdi32::SaveDC(ctx, dc), 1);
            assert_eq!(
                gdi32::IntersectClipRect(ctx, dc, 0, 0, 60, 60),
                gdi32::SIMPLEREGION
            );
            assert_eq!(gdi32::SaveDC(ctx, dc), 2);
            assert_eq!(
                gdi32::IntersectClipRect(ctx, dc, 0, 0, 40, 40),
                gdi32::SIMPLEREGION
            );
            assert!(gdi32::RestoreDC(ctx, dc, -1));
            assert_eq!(clip_rgn(ctx, dc), (1, rect(0, 0, 60, 60)));
            assert!(gdi32::RestoreDC(ctx, dc, 1));
            assert_eq!(clip_rgn(ctx, dc), (1, rect(0, 0, 80, 80)));
        },
    );
}

#[test]
fn select_object_and_indirect() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::select_object_and_indirect"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // objects.c CreateRectRgnIndirect: CreateRectRgn of the RECT (put in order).
            ctx.memory.write(RC, rect(30, 40, 10, 20));
            let rgn = gdi32::CreateRectRgnIndirect(ctx, Ptr::new(RC));
            assert_eq!(rects(rgn), vec![rect(10, 20, 30, 40)]);
            assert!(gdi32::CreateRectRgnIndirect(ctx, Ptr::new(0xffff_fff0)).is_null());
            // SelectObject of a region: ExtSelectClipRgn(RGN_COPY)'s type.
            let dc = memory_dc(ctx, 100, 100);
            assert_eq!(
                gdi32::SelectObject(ctx, dc, rgn).to_raw(),
                gdi32::SIMPLEREGION as u32
            );
            assert_eq!(clip_rgn(ctx, dc), (1, rect(10, 20, 30, 40)));
            // A deleted DC's clip region goes with it.
            assert!(gdi32::DeleteDC(ctx, dc));
            assert!(gdi32::dc_clip(dc).is_none());
        },
    );
}

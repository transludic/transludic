//! Ellipse and Polygon are refused as logged (faked): TRUE drawing nothing for a DC; FALSE for
//! an unknown DC, and for a polygon of fewer than 2 points (Wine: dlls/win32u/dibdrv/graphics.c
//! dibdrv_PolyPolygon, dlls/win32u/painting.c NtGdiEllipse).

use runtime::Context;

use crate::gdi32;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx
}

const PTS: u32 = 0x3f_0000;

#[test]
fn ellipse_and_polygon_refused_as_logged() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::ellipse_and_polygon_refused_as_logged"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            assert!(!dc.is_null());
            let bad = gdi32::HDC::from_raw(0x7777);
            assert!(gdi32::Ellipse(ctx, dc, 0, 0, 8, 6));
            assert!(gdi32::Ellipse(ctx, dc, 4, 4, 4, 4)); // empty: TRUE, nothing to draw
            assert!(!gdi32::Ellipse(ctx, bad, 0, 0, 8, 6));
            ctx.memory.write::<[i32; 6]>(PTS, [0, 0, 5, 0, 2, 4]);
            assert!(gdi32::Polygon(ctx, dc, PTS, 3));
            assert!(gdi32::Polygon(ctx, dc, PTS, 2));
            assert!(!gdi32::Polygon(ctx, dc, PTS, 1));
            assert!(!gdi32::Polygon(ctx, dc, PTS, 0));
            assert!(!gdi32::Polygon(ctx, dc, PTS, -1));
            assert!(!gdi32::Polygon(ctx, bad, PTS, 3));
            let faked = crate::faked::snapshot();
            for what in ["Ellipse:", "Polygon:"] {
                assert!(
                    faked.iter().any(|(_, _, w, _)| w.starts_with(what)),
                    "{what} not logged"
                );
            }
        },
    );
}

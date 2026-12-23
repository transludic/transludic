//! ExtCreateRegion and CreatePolyPolygonRgn: Wine's dlls/gdi32/tests/clipping.c
//! test_ExtCreateRegion (lines 177-262) and test_CreatePolyPolygonRgn (lines 514-559). Expected
//! values are the test's (Windows': the todo_wine checks at 228-231 included).
// provenance: wine-data dlls/gdi32/tests/clipping.c (ported checks: attribution only)

use runtime::Context;

use crate::{
    Ptr, RECT,
    gdi32::{self, HRGN, NULLREGION, SIMPLEREGION},
};

const RGN: u32 = 0x3f_0000;
const XFORM: u32 = 0x3f_1000;
const OUT: u32 = 0x3f_2000;
const PTS: u32 = 0x3f_3000;
const COUNTS: u32 = 0x3f_4000;
const HEADER: u32 = 32; // sizeof(RGNDATAHEADER)
const RGN_SIZE: u32 = HEADER + 2 * 16; // the test's union: a header and two RECTs
const ERROR_INVALID_PARAMETER: u32 = 87;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    ctx.memory.null_page = false;
    ctx
}

fn ext(ctx: &mut Context, xform: u32, count: u32, data: u32) -> HRGN {
    crate::kernel32::SetLastError(ctx, 0xdead_beef);
    gdi32::ExtCreateRegion(ctx, xform, count, data)
}

/// verify_region: the region's box (GetRgnBox) is `rc`, and it is one rectangle (none when empty).
fn verify(ctx: &mut Context, hrgn: HRGN, rc: RECT) {
    assert!(!hrgn.is_null());
    let kind = gdi32::GetRgnBox(ctx, hrgn, Ptr::new(OUT));
    let empty = rc.left == rc.right || rc.top == rc.bottom;
    assert_eq!(kind, if empty { NULLREGION } else { SIMPLEREGION });
    assert_eq!(
        ctx.memory.read::<[i32; 4]>(OUT),
        [rc.left, rc.top, rc.right, rc.bottom]
    );
    let words: [u32; 2] = [
        gdi32::GetRegionData(ctx, hrgn, 0, 0),
        u32::from(!empty) * 16 + HEADER,
    ];
    assert_eq!(words[0], words[1], "GetRegionData's size");
    gdi32::DeleteObject(ctx, hrgn);
}

fn rect(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}

#[test]
fn ext_create_region() {
    crate::test_util::in_own_process(concat!(module_path!(), "::ext_create_region"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let empty = rect(0, 0, 0, 0);
        let rc = rect(111, 222, 333, 444);
        // NULL data (191-193).
        assert!(ext(ctx, 0, 0, 0).is_null());
        assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);
        // dwSize 0, iType 0 (195-205): refused, the error untouched.
        ctx.memory.write::<[u32; 8]>(RGN, [0, 0, 0, 0, 0, 0, 0, 0]);
        ctx.memory
            .write::<[i32; 4]>(RGN + HEADER, [111, 222, 333, 444]);
        assert!(ext(ctx, 0, RGN_SIZE, RGN).is_null());
        assert_eq!(crate::kernel32::GetLastError(ctx), 0xdead_beef);
        // dwSize sizeof(RGNDATAHEADER) - 1 (207-212).
        ctx.memory.write::<u32>(RGN, HEADER - 1);
        assert!(ext(ctx, 0, RGN_SIZE, RGN).is_null());
        assert_eq!(crate::kernel32::GetLastError(ctx), 0xdead_beef);
        // RDH_RECTANGLES, a full header: a count of the header alone is enough (214-223).
        ctx.memory.write::<[u32; 2]>(RGN, [HEADER, 1]);
        let h = ext(ctx, 0, HEADER, RGN);
        verify(ctx, h, empty);
        // A count below the header is refused, ERROR_INVALID_PARAMETER (225-231: todo_wine).
        assert!(ext(ctx, 0, HEADER - 1, RGN).is_null());
        assert_eq!(crate::kernel32::GetLastError(ctx), ERROR_INVALID_PARAMETER);
        let h = ext(ctx, 0, RGN_SIZE, RGN);
        verify(ctx, h, empty);
        // One rectangle, rcBound left empty (239-247).
        ctx.memory.write::<u32>(RGN + 8, 1);
        let h = ext(ctx, 0, RGN_SIZE, RGN);
        verify(ctx, h, rc);
        // Through a 50% scale and (20, 40) (249-261).
        ctx.memory
            .write::<[f32; 6]>(XFORM, [0.5, 0.0, 0.0, 0.5, 20.0, 40.0]);
        let h = ext(ctx, XFORM, RGN_SIZE, RGN);
        verify(ctx, h, rect(76, 151, 187, 262));
    });
}

#[test]
fn create_poly_polygon_rgn_degenerate() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::create_poly_polygon_rgn_degenerate"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let cases: [(&[(i32, i32)], &[i32]); 5] = [
                (&[(0, 0), (0, 0), (0, 0)], &[3]),
                (&[(6, 6), (6, 6), (6, 6)], &[3]),
                (&[(1, 0), (11, 0), (21, 0)], &[3]),
                (&[(0, 0), (0, 0), (0, 0), (6, 6), (6, 6), (6, 6)], &[3, 3]),
                // Points that overflow the edge table.
                (&[(0, 0), (1, 0), (0, i32::MIN)], &[3]),
            ];
            for (n, (pts, counts)) in cases.iter().enumerate() {
                for (i, &(x, y)) in pts.iter().enumerate() {
                    ctx.memory.write::<[i32; 2]>(PTS + 8 * i as u32, [x, y]);
                }
                for (i, &c) in counts.iter().enumerate() {
                    ctx.memory.write::<i32>(COUNTS + 4 * i as u32, c);
                }
                let h = gdi32::CreatePolyPolygonRgn(ctx, PTS, COUNTS, counts.len() as i32, 1);
                assert!(!h.is_null(), "case {n}: region must not be NULL");
                assert_eq!(
                    gdi32::GetRgnBox(ctx, h, Ptr::new(OUT)),
                    NULLREGION,
                    "case {n}"
                );
                gdi32::DeleteObject(ctx, h);
            }
        },
    );
}

fn put_polys(ctx: &mut Context, pts: &[(i32, i32)], counts: &[i32]) {
    for (i, &(x, y)) in pts.iter().enumerate() {
        ctx.memory.write::<[i32; 2]>(PTS + 8 * i as u32, [x, y]);
    }
    for (i, &c) in counts.iter().enumerate() {
        ctx.memory.write::<i32>(COUNTS + 4 * i as u32, c);
    }
}

/// A polygon needing more rectangles than Wine allocates is NULL (Wine: win32u region.c
/// create_polypolygon_region -> alloc_region(nb_points / 2) -> init_region: over
/// INT_MAX / sizeof(RECT) fails). A 1-pixel-wide triangle 2^27 + 1 rows tall: its edges span
/// 2^28 + 2 rows, half of that past 0x7fffffff / 16.
#[test]
fn create_polygon_rgn_too_big_is_null() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::create_polygon_rgn_too_big_is_null"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            put_polys(ctx, &[(0, 0), (1, 0), (0, (1 << 27) + 1)], &[3]);
            assert!(gdi32::CreatePolyPolygonRgn(ctx, PTS, COUNTS, 1, 1).is_null());
        },
    );
}

/// Rows with no active edges between two small triangles far apart are skipped, not walked
/// (each row of Wine's walk adds nothing): two 10-row triangles 2^27 rows apart make their
/// region at once, a complex region whose box spans both.
#[test]
fn create_poly_polygon_rgn_far_apart_is_quick() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::create_poly_polygon_rgn_far_apart_is_quick"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (a, b) = (-(1 << 26), 1 << 26);
            put_polys(
                ctx,
                &[(0, a), (10, a), (0, a + 10), (0, b), (10, b), (0, b + 10)],
                &[3, 3],
            );
            // CPU time, not wall time: the walk this guards against is work on this thread,
            // and a loaded machine stretches the wall clock alone (issue 2569).
            let cpu = crate::test_util::thread_cpu_time();
            let h = gdi32::CreatePolyPolygonRgn(ctx, PTS, COUNTS, 2, 1);
            let cpu = crate::test_util::thread_cpu_time() - cpu;
            assert!(cpu < std::time::Duration::from_secs(2), "{cpu:?} CPU");
            assert!(!h.is_null());
            assert_eq!(
                gdi32::GetRgnBox(ctx, h, Ptr::new(OUT)),
                gdi32::COMPLEXREGION
            );
            let [l, t, _, btm] = ctx.memory.read::<[i32; 4]>(OUT);
            assert_eq!((l, t, btm), (0, a, b + 10));
            gdi32::DeleteObject(ctx, h);
        },
    );
}

/// ExtCreateRegion with a buffer short of nCount rectangles: NULL, the last error untouched
/// (clipping.c 263-271; todo_wine there, so Windows' answer, as at 228-231).
#[test]
fn ext_create_region_short_of_n_count() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::ext_create_region_short_of_n_count"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // RGNDATAHEADER: dwSize, iType RDH_RECTANGLES, nCount 2, nRgnSize, rcBound empty.
            ctx.memory
                .write::<[u32; 8]>(RGN, [HEADER, 1, 2, 0, 0, 0, 0, 0]);
            ctx.memory
                .write::<[i32; 8]>(RGN + HEADER, [10, 10, 20, 20, 30, 30, 40, 40]);
            assert!(ext(ctx, 0, HEADER + 2 * 16 - 1, RGN).is_null());
            assert_eq!(crate::kernel32::GetLastError(ctx), 0xdead_beef);
            let h = ext(ctx, 0, HEADER + 2 * 16, RGN);
            assert!(!h.is_null());
            gdi32::DeleteObject(ctx, h);
        },
    );
}

/// The rectangles of non-rectangular polygons, as Wine 12 makes them (win32u region.c scan
/// conversion): deusex-web tools/wineprobe/gdi32_polygon_rgn.c, output
/// gdi32_polygon_rgn.wine.txt (GetRegionData of each region; size 32 + 16 per rectangle).
#[test]
fn polygon_rects_as_wine() {
    crate::test_util::in_own_process(concat!(module_path!(), "::polygon_rects_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let star = [(5, 0), (8, 10), (0, 3), (10, 3), (2, 10)];
        let far = [
            (0, -1_000_000),
            (10, -1_000_000),
            (0, -999_990),
            (0, 1_000_000),
            (10, 1_000_000),
            (0, 1_000_010),
        ];
        let two = [(0, 0), (6, 0), (3, 6), (4, 2), (12, 2), (12, 8)];
        // (points, counts, mode: 1 ALTERNATE, 2 WINDING)
        let cases: [(&[(i32, i32)], &[i32], i32); 5] = [
            (&[(0, 0), (8, 0), (0, 6)], &[3], 1),
            (&star, &[5], 1),
            (&star, &[5], 2),
            (&far, &[3, 3], 1),
            (&two, &[3, 3], 2),
        ];
        let expected: [&[[i32; 4]]; 5] = [
            // triangle alternate
            &[
                [0, 0, 8, 1],
                [0, 1, 7, 2],
                [0, 2, 6, 3],
                [0, 3, 4, 4],
                [0, 4, 3, 5],
                [0, 5, 2, 6],
            ],
            // star alternate
            &[
                [5, 1, 6, 3],
                [0, 3, 5, 4],
                [6, 3, 10, 4],
                [2, 4, 4, 5],
                [7, 4, 9, 5],
                [3, 5, 4, 6],
                [7, 5, 8, 6],
                [3, 7, 5, 9],
                [6, 7, 8, 9],
                [3, 9, 4, 10],
                [7, 9, 8, 10],
            ],
            // star winding
            &[
                [5, 1, 6, 3],
                [0, 3, 10, 4],
                [2, 4, 9, 5],
                [3, 5, 8, 6],
                [4, 6, 7, 7],
                [3, 7, 8, 8],
                [3, 8, 5, 9],
                [6, 8, 8, 9],
                [3, 9, 4, 10],
                [7, 9, 8, 10],
            ],
            // far triangles
            &[
                [0, -1000000, 10, -999999],
                [0, -999999, 9, -999998],
                [0, -999998, 8, -999997],
                [0, -999997, 7, -999996],
                [0, -999996, 6, -999995],
                [0, -999995, 5, -999994],
                [0, -999994, 4, -999993],
                [0, -999993, 3, -999992],
                [0, -999992, 2, -999991],
                [0, -999991, 1, -999990],
                [0, 1000000, 10, 1000001],
                [0, 1000001, 9, 1000002],
                [0, 1000002, 8, 1000003],
                [0, 1000003, 7, 1000004],
                [0, 1000004, 6, 1000005],
                [0, 1000005, 5, 1000006],
                [0, 1000006, 4, 1000007],
                [0, 1000007, 3, 1000008],
                [0, 1000008, 2, 1000009],
                [0, 1000009, 1, 1000010],
            ],
            // two polygons winding
            &[
                [0, 0, 6, 1],
                [1, 1, 6, 2],
                [1, 2, 12, 3],
                [2, 3, 5, 4],
                [6, 3, 12, 4],
                [2, 4, 4, 5],
                [7, 4, 12, 5],
                [3, 5, 4, 6],
                [8, 5, 12, 6],
                [10, 6, 12, 7],
                [11, 7, 12, 8],
            ],
        ];
        for ((pts, counts, mode), want) in cases.iter().zip(expected) {
            put_polys(ctx, pts, counts);
            let h = gdi32::CreatePolyPolygonRgn(ctx, PTS, COUNTS, counts.len() as i32, *mode);
            assert!(!h.is_null());
            let size = gdi32::GetRegionData(ctx, h, 0x1000, OUT);
            assert_eq!(size, HEADER + 16 * want.len() as u32, "{pts:?} mode {mode}");
            let got: Vec<[i32; 4]> = (0..want.len() as u32)
                .map(|i| ctx.memory.read::<[i32; 4]>(OUT + HEADER + 16 * i))
                .collect();
            assert_eq!(got, want.to_vec(), "{pts:?} mode {mode}");
            gdi32::DeleteObject(ctx, h);
        }
    });
}

//! gdi32 functions the strict import gate flagged for StarCraft (storm.dll, smackw32.dll):
//! regions implemented (Wine: dlls/win32u/region.c; expected values from Wine's
//! dlls/gdi32/tests/clipping.c and region semantics, cited per check), and the refusals
//! (Rectangle, GetDIBits, StretchDIBits) checked to fail as logged.

use runtime::Context;

use crate::{Ptr, RECT, gdi32};

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

const BUF: u32 = 0x3f_0000;

/// Wine: dlls/win32u/region.c NtGdiCreateRectRgn, NtGdiCombineRgn (get_region_type: NULLREGION
/// 1, SIMPLEREGION 2, COMPLEXREGION 3; ERROR 0 for a handle that isn't a region),
/// NtGdiGetRegionData (the size, 32 + 16 per rectangle, with NULL; 0 when the buffer is too
/// small), NtGdiRectInRegion, NtGdiSetRectRgn (the coordinates put in order).
#[test]
fn regions_as_wine() {
    crate::test_util::in_own_process(concat!(module_path!(), "::regions_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let a = gdi32::CreateRectRgn(ctx, 0, 0, 10, 10);
        let b = gdi32::CreateRectRgn(ctx, 20, 0, 30, 10);
        let d = gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
        assert_eq!(gdi32::CombineRgn(ctx, d, a, b, 2), gdi32::COMPLEXREGION); // RGN_OR
        assert_eq!(gdi32::GetRegionData(ctx, d, 0, 0), 32 + 2 * 16);
        assert_eq!(gdi32::GetRegionData(ctx, d, 40, BUF), 0, "too small");
        assert_eq!(gdi32::GetRegionData(ctx, d, 64, BUF), 64);
        let words: [i32; 16] = ctx.memory.read(BUF);
        assert_eq!(&words[..4], &[32, 1, 2, 32]); // dwSize, RDH_RECTANGLES, nCount, nRgnSize
        assert_eq!(&words[4..8], &[0, 0, 30, 10]); // rcBound
        assert_eq!(&words[8..16], &[0, 0, 10, 10, 20, 0, 30, 10]);
        assert_eq!(gdi32::CombineRgn(ctx, d, a, b, 1), gdi32::NULLREGION); // RGN_AND
        assert_eq!(
            gdi32::CombineRgn(ctx, d, a, gdi32::HRGN::null(), 5),
            gdi32::SIMPLEREGION
        ); // RGN_COPY
        assert_eq!(
            gdi32::CombineRgn(ctx, d, a, b, 9),
            gdi32::RGN_ERROR,
            "bad mode"
        );
        assert_eq!(
            gdi32::CombineRgn(ctx, d, a, gdi32::HRGN::null(), 2),
            gdi32::RGN_ERROR,
            "no second source"
        );
        let not_rgn = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF::from_rgb(0, 0, 0));
        assert_eq!(gdi32::CombineRgn(ctx, not_rgn, a, b, 2), gdi32::RGN_ERROR);

        let rc = |ctx: &mut Context, r: [i32; 4]| {
            ctx.memory.write(BUF + 0x100, r);
            Ptr::<RECT>::new(BUF + 0x100)
        };
        let p = rc(ctx, [5, 5, 15, 15]);
        assert!(gdi32::RectInRegion(ctx, a, p));
        let p = rc(ctx, [10, 0, 20, 10]); // touching edges only
        assert!(!gdi32::RectInRegion(ctx, a, p));
        let p = rc(ctx, [15, 15, 5, 5]); // put in order
        assert!(gdi32::RectInRegion(ctx, a, p));
        // An empty rectangle inside the region is in it (Wine's walk, not an intersection).
        let p = rc(ctx, [5, 5, 5, 5]);
        assert!(gdi32::RectInRegion(ctx, a, p));
        assert!(gdi32::SetRectRgn(ctx, d, 4, 4, 2, 2));
        assert_eq!(gdi32::GetRegionData(ctx, d, 64, BUF), 48);
        let words: [i32; 12] = ctx.memory.read(BUF);
        assert_eq!(&words[8..12], &[2, 2, 4, 4]);
        assert!(!gdi32::SetRectRgn(ctx, not_rgn, 0, 0, 1, 1));
        assert!(gdi32::DeleteObject(ctx, d));
    });
}

/// GetPixel reads what SetPixel stored (Wine: dibdrv_GetPixel); CLR_INVALID outside the bitmap
/// or for an unknown DC. Rectangle, GetDIBits and StretchDIBits are refused as logged (faked):
/// Rectangle is TRUE drawing nothing (FALSE for an unknown DC), the others their failure 0.
#[test]
fn pixels_and_refusals() {
    crate::test_util::in_own_process(concat!(module_path!(), "::pixels_and_refusals"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let mut bi = Vec::new();
        for v in [40u32, 4, (-4i32) as u32] {
            bi.extend_from_slice(&v.to_le_bytes());
        }
        bi.extend_from_slice(&1u16.to_le_bytes());
        bi.extend_from_slice(&32u16.to_le_bytes());
        bi.extend_from_slice(&[0; 24]);
        assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &bi));
        let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
        let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x80), 0, 0);
        assert!(!bmp.is_null());
        gdi32::SelectObject(ctx, dc, bmp);
        let c = gdi32::COLORREF::from_rgb(0x12, 0x34, 0x56);
        gdi32::SetPixel(ctx, dc, 2, 1, c);
        assert_eq!(gdi32::GetPixel(ctx, dc, 2, 1), 0x0056_3412);
        assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0);
        assert_eq!(gdi32::GetPixel(ctx, dc, 4, 0), 0xffff_ffff);
        assert_eq!(
            gdi32::GetPixel(ctx, gdi32::HDC::from_raw(0x7777), 0, 0),
            0xffff_ffff
        );

        assert!(gdi32::Rectangle(ctx, dc, 0, 0, 2, 2));
        assert!(!gdi32::Rectangle(
            ctx,
            gdi32::HDC::from_raw(0x7777),
            0,
            0,
            2,
            2
        ));
        assert_eq!(gdi32::GetDIBits(ctx, dc, bmp.to_raw(), 0, 4, 0, BUF, 0), 0);
        assert_eq!(
            gdi32::StretchDIBits(
                ctx,
                dc,
                0,
                0,
                4,
                4,
                0,
                0,
                4,
                4,
                BUF + 0x200,
                BUF,
                0,
                0xcc0020
            ),
            0
        );
        let faked = crate::faked::snapshot();
        for what in ["Rectangle:", "GetDIBits:", "StretchDIBits:"] {
            assert!(
                faked.iter().any(|(_, _, w, _)| w.starts_with(what)),
                "{what} not logged"
            );
        }
    });
}

/// Wine: dlls/win32u/clipping.c NtGdiGetAppClipBox (no clip region: the visible rectangle,
/// SIMPLEREGION; ERROR for an unknown DC), NtGdiPtVisible, NtGdiRectVisible; dlls/win32u/dc.c
/// NtGdiSaveDC (the new level) and NtGdiRestoreDC (a level of 0 or past the saved ones is
/// FALSE; -1 is the latest). Escape: no escape supported (0, faked).
#[test]
fn clip_box_and_saved_levels() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::clip_box_and_saved_levels"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mut bi = Vec::new();
            for v in [40u32, 8, (-6i32) as u32] {
                bi.extend_from_slice(&v.to_le_bytes());
            }
            bi.extend_from_slice(&1u16.to_le_bytes());
            bi.extend_from_slice(&32u16.to_le_bytes());
            bi.extend_from_slice(&[0; 24]);
            assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &bi));
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let bmp =
                gdi32::CreateDIBSection(ctx, dc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x80), 0, 0);
            gdi32::SelectObject(ctx, dc, bmp);
            let out = || Ptr::<RECT>::new(BUF + 0x100);
            assert_eq!(gdi32::GetClipBox(ctx, dc, out()), gdi32::SIMPLEREGION);
            assert_eq!(ctx.memory.read::<[i32; 4]>(BUF + 0x100), [0, 0, 8, 6]);
            let bogus = gdi32::HDC::from_raw(0x7777);
            assert_eq!(gdi32::GetClipBox(ctx, bogus, out()), gdi32::RGN_ERROR);
            assert!(gdi32::PtVisible(ctx, dc, 7, 5));
            assert!(!gdi32::PtVisible(ctx, dc, 8, 0));
            ctx.memory.write(BUF + 0x100, [7i32, 5, 20, 20]);
            assert!(gdi32::RectVisible(ctx, dc, out()));
            ctx.memory.write(BUF + 0x100, [8i32, 0, 20, 20]);
            assert!(!gdi32::RectVisible(ctx, dc, out()));
            // An empty rectangle is never visible (Wine: intersect_rect).
            ctx.memory.write(BUF + 0x100, [2i32, 2, 2, 2]);
            assert!(!gdi32::RectVisible(ctx, dc, out()));
            // A display DC's visible area is the screen, not its 1x1 placeholder bitmap.
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                BUF + 0x300,
                b"DISPLAY\0"
            ));
            let screen = gdi32::CreateDCA(ctx, BUF + 0x300, 0, 0, 0);
            assert!(!screen.is_null());
            {
                assert_eq!(gdi32::GetClipBox(ctx, screen, out()), gdi32::SIMPLEREGION);
                let (w, h) = crate::user32::screen();
                assert_eq!(
                    ctx.memory.read::<[i32; 4]>(BUF + 0x100),
                    [0, 0, w as i32, h as i32]
                );
                assert!(gdi32::PtVisible(ctx, screen, 100, 100));
            }

            assert_eq!(gdi32::SaveDC(ctx, dc), 1);
            assert_eq!(gdi32::SaveDC(ctx, dc), 2);
            assert!(!gdi32::RestoreDC(ctx, dc, 0));
            assert!(!gdi32::RestoreDC(ctx, dc, 3));
            assert!(gdi32::RestoreDC(ctx, dc, -1));
            assert_eq!(
                gdi32::SaveDC(ctx, dc),
                2,
                "back to level 1, so the next is 2"
            );
            assert!(gdi32::RestoreDC(ctx, dc, 1));
            assert_eq!(gdi32::SaveDC(ctx, dc), 1);
            assert_eq!(gdi32::SaveDC(ctx, bogus), 0);
            assert_eq!(gdi32::Escape(ctx, dc, 8, 0, 0, 0), 0); // QUERYESCSUPPORT
        },
    );
}

// provenance: clean (the recorded rows of ticket 3625, probe doom30.c)
//! CreateEllipticRgn, CreateRoundRectRgn, FillRgn, FrameRgn and ExtFloodFill.

use runtime::Context;

use super::tests_canvas3625::{Canvas, process};
use crate::gdi32::COLORREF;
use crate::recorded3625::{DOOM, picture, row};
use crate::{Ptr, gdi32};

const BOX: u32 = 0x3f_1000;
const DATA: u32 = 0x3f_2000;

/// The probe's description of a region: type, box and rectangles.
fn describe(ctx: &mut Context, hrgn: gdi32::HRGN) -> String {
    let kind = gdi32::GetRgnBox(ctx, hrgn, Ptr::new(BOX));
    let b = ctx.memory.read::<[i32; 4]>(BOX);
    let size = gdi32::GetRegionData(ctx, hrgn, 4096, DATA);
    assert!(size >= 32);
    let count = ctx.memory.read::<u32>(DATA + 8);
    let mut out = format!(
        "type {kind} box {},{},{},{} rects {count}:",
        b[0], b[1], b[2], b[3]
    );
    for i in 0..count {
        let r = ctx.memory.read::<[i32; 4]>(DATA + 32 + 16 * i);
        out.push_str(&format!(" {},{},{},{}", r[0], r[1], r[2], r[3]));
    }
    out
}

#[test]
fn round_regions_as_recorded() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::round_regions_as_recorded"),
        || {
            let mut ctx = process();
            let mut rows = 0;
            for line in DOOM.lines() {
                let Some((label, want)) = line.split_once(": ") else {
                    continue;
                };
                let Some((name, args)) = label.split_once(' ') else {
                    continue;
                };
                let n: Vec<i32> = args.split(',').filter_map(|v| v.parse().ok()).collect();
                let hrgn = match (name, n.as_slice()) {
                    ("CreateEllipticRgn", &[a, b, c, d]) => {
                        gdi32::CreateEllipticRgn(&mut ctx, a, b, c, d)
                    }
                    ("CreateRoundRectRgn", &[a, b, c, d, e, f]) => {
                        gdi32::CreateRoundRectRgn(&mut ctx, a, b, c, d, e, f)
                    }
                    _ => continue,
                };
                rows += 1;
                assert_eq!(describe(&mut ctx, hrgn), want, "{label}");
                gdi32::DeleteObject(&mut ctx, hrgn);
            }
            assert_eq!(rows, 24);
        },
    );
}

#[test]
fn huge_round_regions_reserve_nothing() {
    let mut ctx = crate::test_util::context();
    assert!(gdi32::CreateEllipticRgn(&mut ctx, i32::MIN, i32::MIN, i32::MAX, i32::MAX).is_null());
    // Square corners need no rows of their own, whatever the size.
    let plain = gdi32::CreateRoundRectRgn(&mut ctx, i32::MIN, i32::MIN, i32::MAX, i32::MAX, 0, 0);
    assert!(!plain.is_null());
    gdi32::DeleteObject(&mut ctx, plain);
}

/// Draws on a cleared canvas and compares result, last error and picture with the row.
fn check(ctx: &mut Context, c: &Canvas, label: &str, draw: impl FnOnce(&mut Context) -> bool) {
    c.clear(ctx);
    crate::kernel32::SetLastError(ctx, 0xdead_beef);
    let ok = draw(ctx);
    let error = crate::kernel32::GetLastError(ctx);
    assert_eq!(
        format!("{}, error {error:x}", u32::from(ok)),
        row(DOOM, label),
        "{label}"
    );
    assert_eq!(c.picture(ctx), picture(DOOM, label), "{label}");
}

#[test]
fn fill_and_frame_as_recorded() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::fill_and_frame_as_recorded"),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            let c = Canvas::new(ctx);
            let dc = c.dc;
            let red = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(255, 0, 0));
            let r = gdi32::CreateEllipticRgn(ctx, 2, 1, 20, 13);
            let null = gdi32::HGDIOBJ::null();
            let no_dc = gdi32::HDC::null();
            check(ctx, &c, "FillRgn ellipse", |x| {
                gdi32::FillRgn(x, dc, r, red)
            });
            check(ctx, &c, "FillRgn NULL brush", |x| {
                gdi32::FillRgn(x, dc, r, null)
            });
            check(ctx, &c, "FillRgn NULL region", |x| {
                gdi32::FillRgn(x, dc, null, red)
            });
            check(ctx, &c, "FillRgn NULL dc", |x| {
                gdi32::FillRgn(x, no_dc, r, red)
            });
            for (label, w, h) in [
                ("FrameRgn 1,1", 1, 1),
                ("FrameRgn 3,2", 3, 2),
                ("FrameRgn 0,1", 0, 1),
                ("FrameRgn -2,2", -2, 2),
                ("FrameRgn 40,40", 40, 40),
            ] {
                check(ctx, &c, label, |x| gdi32::FrameRgn(x, dc, r, red, w, h));
            }
            check(ctx, &c, "FrameRgn NULL region", |x| {
                gdi32::FrameRgn(x, dc, null, red, 1, 1)
            });
            check(ctx, &c, "FrameRgn NULL brush", |x| {
                gdi32::FrameRgn(x, dc, r, null, 1, 1)
            });
            gdi32::SetViewportOrgEx(ctx, dc, 3, 1, 0);
            check(ctx, &c, "FillRgn, viewport 3,1", |x| {
                gdi32::FillRgn(x, dc, r, red)
            });
            check(ctx, &c, "FrameRgn, viewport 3,1", |x| {
                gdi32::FrameRgn(x, dc, r, red, 1, 1)
            });
        },
    );
}

#[test]
fn ext_flood_fill_as_recorded() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::ext_flood_fill_as_recorded"),
        || {
            let mut ctx = process();
            let ctx = &mut ctx;
            let c = Canvas::new(ctx);
            let dc = c.dc;
            let red = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(255, 0, 0));
            let blue = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(0, 0, 255));
            let r = gdi32::CreateEllipticRgn(ctx, 2, 1, 20, 13);
            gdi32::SelectObject(ctx, dc, blue);
            // (COLORREFs: red 0x0000ff, white 0xffffff.)
            let (red_rgb, white) = (0x00_00ff, 0x00ff_ffff);
            let fill = |ctx: &mut Context, label: &str, x: i32, y: i32, color: u32, kind: u32| {
                c.clear(ctx);
                assert!(gdi32::FrameRgn(ctx, dc, r, red, 1, 1));
                crate::kernel32::SetLastError(ctx, 0xdead_beef);
                let ok = gdi32::ExtFloodFill(ctx, dc, x, y, color, kind);
                let error = crate::kernel32::GetLastError(ctx);
                assert_eq!(
                    format!("{}, error {error:x}", u32::from(ok)),
                    row(DOOM, label),
                    "{label}"
                );
                assert_eq!(c.picture(ctx), picture(DOOM, label), "{label}");
            };
            fill(ctx, "ExtFloodFill border red, inside", 10, 6, red_rgb, 0);
            fill(
                ctx,
                "ExtFloodFill border red, on the border",
                10,
                1,
                red_rgb,
                0,
            );
            fill(ctx, "ExtFloodFill surface white, inside", 10, 6, white, 1);
            fill(ctx, "ExtFloodFill surface white, outside", 0, 0, white, 1);
            fill(ctx, "ExtFloodFill surface red, on white", 10, 6, red_rgb, 1);
            fill(ctx, "ExtFloodFill surface red, on red", 10, 1, red_rgb, 1);
            fill(ctx, "ExtFloodFill off the bitmap", 100, 6, red_rgb, 0);
            fill(ctx, "ExtFloodFill -1,0", -1, 0, red_rgb, 0);
            fill(ctx, "ExtFloodFill type 2", 10, 6, red_rgb, 2);
            let clip = gdi32::CreateRectRgn(ctx, 4, 3, 12, 9);
            gdi32::SelectClipRgn(ctx, dc, clip);
            fill(
                ctx,
                "ExtFloodFill border red, clipped 4,3,12,9",
                10,
                6,
                red_rgb,
                0,
            );
            fill(
                ctx,
                "ExtFloodFill start outside the clip",
                15,
                6,
                red_rgb,
                0,
            );
            crate::kernel32::SetLastError(ctx, 0xdead_beef);
            let ok = gdi32::ExtFloodFill(ctx, gdi32::HDC::null(), 1, 1, 0, 0);
            let error = crate::kernel32::GetLastError(ctx);
            assert_eq!(
                format!("{}, error {error:x}", u32::from(ok)),
                row(DOOM, "ExtFloodFill NULL dc")
            );
        },
    );
}

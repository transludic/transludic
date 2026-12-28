// provenance: clean (recorded rows of a review probe, user32/testdata/doom_rev_gui.wine.txt)
//! FrameRgn and ExtFloodFill against further recorded rows:
//! "# gdi32: build_module Loaded L"C:\\windows\\system32\\gdi32.dll" ...: builtin".

use runtime::Context;

use super::tests_canvas3625::{Canvas, process};
use crate::gdi32::{self, COLORREF};
use crate::kernel32::{GetLastError, SetLastError};
use crate::recorded3625::{picture, row};
use crate::test_util::in_own_process;

const REV: &str = include_str!("../user32/testdata/doom_rev_gui.wine.txt");

fn check(ctx: &mut Context, c: &Canvas, label: &str, draw: impl FnOnce(&mut Context) -> bool) {
    c.clear(ctx);
    SetLastError(ctx, 0xdead_beef);
    let ok = draw(ctx);
    let got = format!("{}, error {:x}", u32::from(ok), GetLastError(ctx));
    assert_eq!(got, row(REV, label), "{label}");
    assert_eq!(c.picture(ctx), picture(REV, label), "{label}");
}

#[test]
fn an_empty_region_has_no_frame() {
    in_own_process(
        concat!(module_path!(), "::an_empty_region_has_no_frame"),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            let red = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(255, 0, 0));
            let empty = gdi32::CreateRectRgn(ctx, 0, 0, 0, 0);
            assert!(!empty.is_null(), "setup: the region");
            let dc = c.dc;
            check(ctx, &c, "FrameRgn empty region", |x| {
                gdi32::FrameRgn(x, dc, empty, red, 1, 1)
            });
        },
    );
}

#[test]
fn an_unknown_flood_fill_type_fills_the_surface() {
    in_own_process(
        concat!(
            module_path!(),
            "::an_unknown_flood_fill_type_fills_the_surface"
        ),
        || {
            let ctx = &mut process();
            let c = Canvas::new(ctx);
            let blue = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(0, 0, 255));
            gdi32::SelectObject(ctx, c.dc, blue);
            let dc = c.dc;
            check(
                ctx,
                &c,
                "ExtFloodFill type 2, the pixel has the colour",
                |x| gdi32::ExtFloodFill(x, dc, 3, 3, 0x00ff_ffff, 2),
            );
        },
    );
}

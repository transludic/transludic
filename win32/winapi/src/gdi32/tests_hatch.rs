// SPDX-License-Identifier: Apache-2.0
//! Hatched brushes: the six patterns, the brush origin, OPAQUE and TRANSPARENT, ROP2 mixes, the
//! clip region, each bit depth, and the calls that fill with a brush.
// provenance: clean learn.microsoft.com CreateHatchBrush, SetBrushOrgEx, SetBkMode; Wine dlls/gdi32/tests/dib.c "hatch brushes"

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, COLORREF, HDC, R2},
};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const PATCOPY: u32 = 0x00f0_0021;
const LINE: COLORREF = COLORREF(0x0000ff);
const BACK: u32 = 0x00ff00;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A 16 x 16 DIB section of `bpp` bits in a DC; at 8 bits or fewer its first colours are white,
/// red and green.
fn page(ctx: &mut Context, bpp: u32, height: i32) -> HDC {
    let colors = if bpp == 1 { 2 } else { 3 };
    let header = [40, 16, height as u32, bpp << 16 | 1, 0, 0, 0, 0, colors, 0];
    ctx.memory.write::<[u32; 10]>(BI, header);
    let table = [0xff_ffff, 0xff_0000, 0x00_ff00];
    ctx.memory.write::<[u32; 3]>(BI + 40, table);
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let (bi, out) = (Ptr::new(BI), Ptr::new(BITS_OUT));
    let bmp = gdi32::CreateDIBSection(ctx, dc, bi, 0, out, 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    gdi32::SetBkColor(ctx, dc, BACK);
    dc
}

fn hatch(ctx: &mut Context, dc: HDC, style: u32) {
    let brush = gdi32::CreateHatchBrush(ctx, style, LINE);
    assert!(!brush.is_null());
    gdi32::SelectObject(ctx, dc, brush);
}

fn picture(ctx: &mut Context, dc: HDC, w: i32, h: i32) -> Vec<String> {
    (0..h)
        .map(|y| {
            (0..w)
                .map(|x| match gdi32::GetPixel(ctx, dc, x, y) {
                    0x0000ff => '#',
                    0x00ff00 => 'o',
                    0 | 0xff_ffff => '.',
                    c => panic!("({x}, {y}) is {c:#x}"),
                })
                .collect()
        })
        .collect()
}

fn test(name: &str, body: impl FnOnce(&mut Context)) {
    crate::test_util::in_own_process(
        &format!("{}::{name}", module_path!()),
        || body(&mut setup()),
    );
}

#[test]
fn the_six_patterns() {
    test("the_six_patterns", |ctx| {
        let dc = page(ctx, 32, -16);
        let lines: [&dyn Fn(i32, i32) -> bool; 6] = [
            &|_, y| y == 3,
            &|x, _| x == 4,
            &|x, y| x == y,
            &|x, y| x + y == 7,
            &|x, y| y == 3 || x == 4,
            &|x, y| x == y || x + y == 7,
        ];
        for (style, line) in (0u32..).zip(lines) {
            hatch(ctx, dc, style);
            assert!(gdi32::PatBlt(ctx, dc, 0, 0, 16, 16, PATCOPY));
            let want: Vec<String> = (0..16)
                .map(|y| {
                    (0..16)
                        .map(|x| if line(x & 7, y & 7) { '#' } else { 'o' })
                        .collect()
                })
                .collect();
            assert_eq!(picture(ctx, dc, 16, 16), want, "style {style}");
        }
    });
}

#[test]
fn origin_background_mode_clip_and_mix() {
    test("origin_background_mode_clip_and_mix", |ctx| {
        let dc = page(ctx, 32, 16); // bottom-up
        hatch(ctx, dc, 4);
        gdi32::SetBkMode(ctx, dc, 1);
        assert!(gdi32::SetBrushOrgEx(ctx, dc, -3, 6, Ptr::new(0)));
        gdi32::IntersectClipRect(ctx, dc, 0, 0, 12, 3);
        assert!(gdi32::PatBlt(ctx, dc, 0, 0, 16, 16, PATCOPY));
        // The vertical line at column 4 - 3, the horizontal one at row 3 + 6 - 8.
        assert_eq!(
            picture(ctx, dc, 16, 4),
            [
                ".#.......#......",
                "############....",
                ".#.......#......",
                "................"
            ]
        );
        // XOR, twice: gone again. (PatBlt's PATINVERT, and Rectangle under the DC's ROP2.)
        assert!(gdi32::PatBlt(ctx, dc, 0, 0, 16, 16, 0x005a_0049));
        assert_eq!(picture(ctx, dc, 16, 4), vec![".".repeat(16); 4]);
        let null = gdi32::CreatePen(ctx, 5, 0, LINE);
        gdi32::SelectObject(ctx, dc, null);
        gdi32::SetROP2(ctx, dc, Ok(R2::XORPEN));
        assert!(gdi32::Rectangle(ctx, dc, 0, 0, 9, 9));
        assert_eq!(
            picture(ctx, dc, 16, 2),
            [
                ".#......".to_owned() + "........",
                "########........".to_owned()
            ]
        );
        assert!(gdi32::Rectangle(ctx, dc, 0, 0, 9, 9));
        assert_eq!(picture(ctx, dc, 16, 4), vec![".".repeat(16); 4]);
    });
}

#[test]
fn every_depth() {
    test("every_depth", |ctx| {
        for bpp in [4, 8, 16, 24, 32] {
            let dc = page(ctx, bpp, 16);
            hatch(ctx, dc, 3);
            assert!(gdi32::PatBlt(ctx, dc, 1, 1, 8, 2, PATCOPY));
            assert_eq!(
                picture(ctx, dc, 10, 4),
                ["..........", ".ooooo#oo.", ".oooo#ooo.", ".........."],
                "{bpp} bits"
            );
        }
        // Monochrome: the background colour's entry between the lines, the other one on them.
        let dc = page(ctx, 1, 16);
        gdi32::SetBkColor(ctx, dc, 0xff_ffff);
        hatch(ctx, dc, 1);
        assert!(gdi32::PatBlt(ctx, dc, 0, 0, 16, 16, PATCOPY));
        assert_eq!(picture(ctx, dc, 16, 1), ["....#.......#..."]);
    });
}

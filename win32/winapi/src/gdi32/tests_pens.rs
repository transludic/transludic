// SPDX-License-Identifier: Apache-2.0
//! What pens other than a solid one a pixel wide draw: dashes and their gaps, wide lines with
//! caps, joins and dashes, hatched and patterned pens, and Rectangle, RoundRect, Arc and Polyline
//! with them. Expected pixels follow Microsoft's CreatePen, ExtCreatePen and "Geometric Wide
//! Lines" pages and the pixels of Wine's dlls/gdi32/tests/dib.c.
// provenance: clean learn.microsoft.com CreatePen, ExtCreatePen, SetBkMode, SetMiterLimit; Wine dlls/gdi32/tests/dib.c

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, COLORREF, GetStockObjectArg, HDC, HGDIOBJ, R2},
};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const ARGS: u32 = 0x3f_2000;
const W: i32 = 64;
const H: i32 = 32;

const PS_SOLID: u32 = 0;
const PS_DASH: u32 = 1;
const PS_DOT: u32 = 2;
const PS_DASHDOT: u32 = 3;
const PS_DASHDOTDOT: u32 = 4;
const PS_INSIDEFRAME: u32 = 6;
const PS_USERSTYLE: u32 = 7;
const PS_ALTERNATE: u32 = 8;
const PS_GEOMETRIC: u32 = 0x1_0000;
const PS_ENDCAP_SQUARE: u32 = 0x100;
const PS_ENDCAP_FLAT: u32 = 0x200;
const PS_JOIN_BEVEL: u32 = 0x1000;
const PS_JOIN_MITER: u32 = 0x2000;
const TRANSPARENT: i32 = 1;

/// A 64 x 32 top-down 32-bit DIB section in a DC: red text, green background, blue brush.
struct Page {
    ctx: Context,
    dc: HDC,
    bits: u32,
}

const RED: COLORREF = COLORREF(0x0000ff);
const GREEN: u32 = 0x00ff00;
const BLUE: COLORREF = COLORREF(0xff0000);

impl Page {
    fn new() -> Page {
        let mut ctx = crate::test_util::context_of(4 << 20);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
        crate::kernel32::mappings().set_limit(4 << 20);
        ctx.memory.null_page = false;
        let header = [40, W as u32, (-H) as u32, 32 << 16 | 1, 0, 0, 0, 0, 0, 0];
        ctx.memory.write::<[u32; 10]>(BI, header);
        let dc = gdi32::CreateCompatibleDC(&mut ctx, HDC::null());
        let (bi, out) = (Ptr::new(BI), Ptr::new(BITS_OUT));
        let bmp = gdi32::CreateDIBSection(&mut ctx, dc, bi, 0, out, 0, 0);
        assert!(!bmp.is_null());
        gdi32::SelectObject(&mut ctx, dc, bmp);
        gdi32::SetBkColor(&mut ctx, dc, GREEN);
        let brush = gdi32::CreateSolidBrush(&mut ctx, BLUE);
        gdi32::SelectObject(&mut ctx, dc, brush);
        let bits = ctx.memory.read::<u32>(BITS_OUT);
        let mut page = Page { ctx, dc, bits };
        page.clear();
        page
    }

    fn clear(&mut self) {
        for i in 0..(W * H) as u32 {
            self.ctx.memory.write::<u32>(self.bits + i * 4, 0xcccc_cccc);
        }
    }

    fn select(&mut self, h: HGDIOBJ) {
        assert!(!h.is_null());
        assert!(!gdi32::SelectObject(&mut self.ctx, self.dc, h).is_null());
    }

    fn pen(&mut self, style: u32, width: i32) {
        let pen = gdi32::CreatePen(&mut self.ctx, style, width, RED);
        self.select(pen);
    }

    /// ExtCreatePen with a red solid brush, or `brush`.
    fn ext(&mut self, style: u32, width: u32, brush: [u32; 3], entries: &[u32]) {
        self.ctx.memory.write::<[u32; 3]>(ARGS, brush);
        for (i, e) in (0u32..).zip(entries) {
            self.ctx.memory.write::<u32>(ARGS + 0x20 + i * 4, *e);
        }
        let n = entries.len() as u32;
        let at = if n == 0 { 0 } else { ARGS + 0x20 };
        let pen = gdi32::ExtCreatePen(&mut self.ctx, style, width, ARGS, n, at);
        self.select(pen);
    }

    fn line(&mut self, x0: i32, y0: i32, x1: i32, y1: i32) {
        assert!(gdi32::MoveToEx(&mut self.ctx, self.dc, x0, y0, Ptr::new(0)));
        assert!(gdi32::LineTo(&mut self.ctx, self.dc, x1, y1));
    }

    fn polyline(&mut self, points: &[(i32, i32)]) {
        for (i, p) in (0u32..).zip(points) {
            self.ctx.memory.write::<[i32; 2]>(ARGS + i * 8, [p.0, p.1]);
        }
        assert!(gdi32::Polyline(
            &mut self.ctx,
            self.dc,
            ARGS,
            points.len() as i32
        ));
    }

    fn rectangle(&mut self, l: i32, t: i32, r: i32, b: i32) {
        assert!(gdi32::Rectangle(&mut self.ctx, self.dc, l, t, r, b));
    }

    fn px(&self, x: i32, y: i32) -> char {
        assert!((0..W).contains(&x) && (0..H).contains(&y));
        let at = self.bits + ((y * W + x) * 4) as u32;
        match self.ctx.memory.read::<u32>(at) {
            0xcccc_cccc => '.',
            0xff_0000 => '#',
            0x00_ff00 => 'o',
            0x00_00ff => 'b',
            0xffff_ffff => 'w',
            other => panic!("({x}, {y}) is {other:#x}"),
        }
    }

    fn row(&self, y: i32, x: std::ops::Range<i32>) -> String {
        x.map(|x| self.px(x, y)).collect()
    }

    fn column(&self, x: i32, y: std::ops::Range<i32>) -> String {
        y.map(|y| self.px(x, y)).collect()
    }

    fn rows(&self, x: std::ops::Range<i32>, y: std::ops::Range<i32>) -> Vec<String> {
        y.map(|y| self.row(y, x.clone())).collect()
    }

    fn count(&self, c: char) -> usize {
        (0..H).map(|y| self.row(y, 0..W).matches(c).count()).sum()
    }
}

const SOLID: [u32; 3] = [0, 0xff, 0];

fn test(name: &str, body: impl FnOnce(&mut Page)) {
    crate::test_util::in_own_process(&format!("{}::{name}", module_path!()), || {
        body(&mut Page::new())
    });
}

#[test]
fn dashes_and_gaps_of_thin_pens() {
    test("dashes_and_gaps_of_thin_pens", |p| {
        // Each style starts anew at a LineTo; the end point isn't drawn.
        for (style, want) in [
            (PS_DASH, "##################oooooo########"),
            (PS_DOT, "###ooo###ooo###ooo###ooo###ooo##"),
            (PS_DASHDOT, "#########oooooo###oooooo########"),
            (PS_DASHDOTDOT, "#########ooo###ooo###ooo########"),
        ] {
            p.pen(style, 1);
            p.clear();
            p.line(2, 3, 34, 3);
            assert_eq!(p.row(3, 2..35), format!("{want}."), "style {style}");
            // Backwards and down, from the line's own start.
            p.line(40, 31, 40, 5);
            let back: String = p.column(40, 6..32).chars().rev().collect();
            assert_eq!(back, want[..26], "style {style} upwards");
        }
        gdi32::SetBkMode(&mut p.ctx, p.dc, TRANSPARENT);
        p.pen(PS_DASH, 0);
        p.clear();
        p.line(2, 3, 34, 3);
        assert_eq!(p.row(3, 2..34), "##################......########");
        // Wider than a device unit, CreatePen's dashes are solid.
        p.pen(PS_DASH, 3);
        p.clear();
        p.line(4, 10, 34, 10);
        assert_eq!(p.row(10, 4..34), "#".repeat(30));
        assert_eq!(p.count('o'), 0);
    });
}

#[test]
fn user_styles_run_on_along_a_polyline() {
    test("user_styles_run_on_along_a_polyline", |p| {
        // An odd number of entries: the second time round, dashes and gaps change places.
        p.ext(PS_USERSTYLE, 1, SOLID, &[2, 1, 1]);
        p.polyline(&[(0, 0), (20, 0), (20, 20)]);
        // 6 on, 3 off, 3 on, 6 off, 3 on, 3 off; the gaps stay as they were, in OPAQUE mode too
        // (the same case is recorded in testdata/pen_pictures.wine.txt).
        assert_eq!(p.row(0, 0..20), "######...###......##");
        assert_eq!(p.column(20, 0..20), "#...######...###....");
        // PS_ALTERNATE: every other pixel, and nothing between.
        p.clear();
        p.ext(PS_ALTERNATE, 1, SOLID, &[]);
        p.polyline(&[(0, 0), (3, 0), (3, 4)]);
        assert_eq!(p.row(0, 0..4), "#.#.");
        assert_eq!(p.column(3, 0..5), ".#.#.");
    });
}

#[test]
fn wide_lines_have_round_ends() {
    test("wide_lines_have_round_ends", |p| {
        p.pen(PS_SOLID, 5);
        p.line(10, 10, 20, 10);
        assert_eq!(
            p.rows(6..25, 7..14),
            [
                "...................",
                "...#############...",
                "..###############..",
                "..###############..",
                "..###############..",
                "...#############...",
                "...................",
            ]
        );
        // A line back over itself mixes each pixel once.
        p.clear();
        gdi32::SetROP2(&mut p.ctx, p.dc, Ok(R2::NOT));
        p.polyline(&[(10, 10), (20, 10), (10, 10)]);
        let other = p.ctx.memory.read::<u32>(p.bits + (10 * W as u32 + 15) * 4);
        assert_eq!(other, !0xcccc_cccc);
    });
}

#[test]
fn geometric_caps_joins_and_miter_limit() {
    test("geometric_caps_joins_and_miter_limit", |p| {
        let corner = [(4, 4), (14, 4), (14, 14)];
        let base = PS_GEOMETRIC | PS_ENDCAP_FLAT;
        p.ext(base | PS_JOIN_MITER, 6, SOLID, &[]);
        p.polyline(&corner);
        assert_eq!(p.row(0, 0..20), ".".repeat(20));
        assert_eq!(p.row(1, 0..20), "....#############...");
        assert_eq!(p.row(6, 0..20), "....#############...");
        assert_eq!(p.row(7, 0..20), "...........######...");
        assert_eq!(p.row(13, 0..20), "...........######...");
        assert_eq!(p.row(14, 0..20), ".".repeat(20));
        p.clear();
        // The miter length of a right angle is 1.41 pen widths.
        assert!(gdi32::SetMiterLimit(&mut p.ctx, p.dc, 1.2, 0));
        p.polyline(&corner);
        assert_eq!(p.px(16, 1), '.', "past the limit the corner is cut");
        assert_eq!(p.px(16, 6), '#');
        p.clear();
        p.ext(
            PS_GEOMETRIC | PS_ENDCAP_SQUARE | PS_JOIN_BEVEL,
            6,
            SOLID,
            &[],
        );
        p.polyline(&corner);
        assert_eq!(p.px(16, 1), '.');
        assert_eq!(
            p.row(4, 0..6),
            ".#####",
            "a square cap is half a width long"
        );
        assert_eq!(p.column(12, 12..20), "#####...");
        // A line without length has no direction for a square cap; only a round one is drawn
        // (recorded: testdata/pen_rules.wine.txt "round ends").
        p.clear();
        p.line(30, 10, 30, 10);
        assert_eq!(p.count('#'), 0);
    });
}

#[test]
fn geometric_dashes_count_pen_widths_and_leave_gaps() {
    test("geometric_dashes_count_pen_widths_and_leave_gaps", |p| {
        let flat = PS_GEOMETRIC | PS_ENDCAP_FLAT | PS_JOIN_BEVEL;
        p.ext(flat | PS_DASHDOT, 4, SOLID, &[]);
        p.line(2, 8, 40, 8);
        // 3 widths on, 1 off, 1 on, 1 off; gaps stay even in OPAQUE mode.
        let want = "############....####....############..";
        for y in 6..10 {
            assert_eq!(p.row(y, 2..40), want, "row {y}");
        }
        assert_eq!(p.row(5, 0..W), ".".repeat(64));
        assert_eq!(p.row(10, 0..W), ".".repeat(64));
        // A user style's lengths are logical units.
        p.ext(flat | PS_USERSTYLE, 4, SOLID, &[5, 3]);
        p.line(2, 20, 20, 20);
        assert_eq!(p.row(20, 2..21), "#####...#####...##.");
    });
}

#[test]
fn width_and_ends_go_through_the_mapping() {
    test("width_and_ends_go_through_the_mapping", |p| {
        const MM_ANISOTROPIC: i32 = 8;
        gdi32::SetMapMode(&mut p.ctx, p.dc, MM_ANISOTROPIC);
        assert!(gdi32::SetWindowExtEx(&mut p.ctx, p.dc, 1, 1, 0));
        assert!(gdi32::SetViewportExtEx(&mut p.ctx, p.dc, 4, 2, 0));
        p.ext(PS_GEOMETRIC | PS_ENDCAP_FLAT, 1, SOLID, &[]);
        // Two rows high across, four columns wide down.
        p.line(1, 2, 5, 2);
        assert_eq!(
            p.rows(3..21, 2..7),
            [
                "..................",
                ".################.",
                ".################.",
                "..................",
                "..................",
            ]
        );
        p.clear();
        p.line(4, 2, 4, 5);
        assert_eq!(p.row(5, 12..21), "..####...");
        assert_eq!(p.column(16, 3..11), ".######.");
        // A thin line's ends are mapped too, and CreatePen's width 1 is now 4 pixels.
        p.clear();
        p.pen(PS_SOLID, 0);
        p.line(1, 1, 3, 1);
        assert_eq!(p.row(2, 3..13), ".########.");
        assert_eq!(p.count('#'), 8);
        p.clear();
        p.pen(PS_DASH, 1);
        p.line(4, 2, 4, 5);
        assert_eq!(p.row(7, 12..21), "..####...");
    });
}

#[test]
fn rectangles_with_dashed_wide_and_inside_frame_pens() {
    test("rectangles_with_dashed_wide_and_inside_frame_pens", |p| {
        // Dashed: from the top right round by the left, without starting again.
        p.pen(PS_DASH, 1);
        p.rectangle(2, 2, 22, 12);
        let steps: String = (0..19)
            .map(|i| p.px(21 - i, 2))
            .chain((0..9).map(|i| p.px(2, 2 + i)))
            .chain((0..19).map(|i| p.px(2 + i, 11)))
            .chain((0..9).map(|i| p.px(21, 11 - i)))
            .collect();
        let want: String = (0..56)
            .map(|i| if i % 24 < 18 { '#' } else { 'o' })
            .collect();
        assert_eq!(steps, want);
        assert_eq!(p.count('b'), 18 * 8);
        // One pixel: nothing at all.
        for style in [PS_DASH, PS_SOLID] {
            p.pen(style, 1);
            p.clear();
            p.rectangle(5, 5, 6, 6);
            assert_eq!(p.count('.'), (W * H) as usize, "style {style}");
        }
        // Wide: half the pen on each side of the outline, its corners round.
        p.pen(PS_SOLID, 4);
        p.rectangle(10, 10, 30, 25);
        assert_eq!(
            p.row(16, 6..34),
            "..####".to_owned() + &"b".repeat(15) + "####..."
        );
        assert_eq!(p.px(8, 8), '.');
        assert_eq!(p.px(9, 9), '#');
        // PS_INSIDEFRAME: all of the pen inside.
        p.clear();
        p.pen(PS_INSIDEFRAME, 4);
        p.rectangle(10, 10, 30, 25);
        assert_eq!(
            p.row(16, 6..34),
            "....####".to_owned() + &"b".repeat(12) + "####...."
        );
        assert_eq!(
            p.column(20, 7..28),
            "...####".to_owned() + &"b".repeat(7) + "####..."
        );
        // Under XOR each pixel is mixed once: twice drawn is not drawn.
        p.clear();
        gdi32::SetROP2(&mut p.ctx, p.dc, Ok(R2::XORPEN));
        p.pen(PS_SOLID, 4);
        p.rectangle(10, 10, 30, 25);
        p.rectangle(10, 10, 30, 25);
        assert_eq!(p.count('.'), (W * H) as usize);
    });
}

#[test]
fn hatched_and_patterned_pens() {
    test("hatched_and_patterned_pens", |p| {
        // BS_HATCHED, HS_VERTICAL: columns 4, 12, 20... in red on the background.
        let flat = PS_GEOMETRIC | PS_ENDCAP_FLAT;
        p.ext(flat, 4, [2, 0xff, 1], &[]);
        p.line(0, 8, 16, 8);
        assert_eq!(p.row(8, 0..17), "oooo#ooooooo#ooo.");
        gdi32::SetBkMode(&mut p.ctx, p.dc, TRANSPARENT);
        p.clear();
        p.line(0, 8, 16, 8);
        assert_eq!(p.row(8, 0..17), "....#.......#....");
        // A 1-bit pattern: 0 the text colour, 1 the background; the pen keeps its own copy.
        gdi32::SetTextColor(&mut p.ctx, p.dc, RED.0);
        for y in 0..8u32 {
            p.ctx
                .memory
                .write::<[u8; 2]>(ARGS + 0x100 + y * 2, [0x0f, 0]);
        }
        let bmp = gdi32::CreateBitmap(&mut p.ctx, 8, 8, 1, 1, ARGS + 0x100);
        p.ext(flat, 4, [3, 0, bmp.to_raw()], &[]);
        assert!(gdi32::DeleteObject(&mut p.ctx, bmp));
        p.clear();
        p.line(2, 8, 18, 8);
        assert_eq!(p.row(8, 0..19), "..##oooo####oooo##.");
        // Deleting the pen forgets the pattern.
        let old = gdi32::GetStockObject(&mut p.ctx, Ok(GetStockObjectArg::BLACK_PEN));
        let pen = gdi32::SelectObject(&mut p.ctx, p.dc, old);
        assert!(super::ext_pen::pen_pattern(pen).is_some());
        assert!(gdi32::DeleteObject(&mut p.ctx, pen));
        assert!(super::ext_pen::pen_pattern(pen).is_none());
    });
}

#[test]
fn round_shapes_with_other_pens() {
    test("round_shapes_with_other_pens", |p| {
        // A whole ellipse, 21 x 21 around (20, 15), three pixels wide.
        p.pen(PS_SOLID, 3);
        let whole = (30, 15, 30, 15);
        let arc = |p: &mut Page, (x1, y1, x2, y2): (i32, i32, i32, i32)| {
            let (ctx, dc) = (&mut p.ctx, p.dc);
            assert!(gdi32::Arc(ctx, dc, 10, 5, 31, 26, x1, y1, x2, y2));
        };
        arc(p, whole);
        let (row, column) = (p.row(15, 0..W), p.column(20, 0..H));
        assert_eq!(&row[..34], ".........###.................###..");
        assert_eq!(&column[..29], "....###.................###..");
        // A quarter, counterclockwise from the right to the top.
        p.clear();
        arc(p, (40, 15, 20, 0));
        assert_eq!(p.row(15, 28..33), ".###.");
        assert_eq!(p.column(20, 3..8), ".###.");
        assert_eq!(p.px(10, 15), '.');
        assert_eq!(p.px(20, 25), '.');
        // A dashed one has gaps in the background colour.
        p.clear();
        p.pen(PS_DASH, 1);
        arc(p, whole);
        assert!(p.count('#') > p.count('o') && p.count('o') >= 6);
        assert_eq!(p.count('b'), 0);

        p.clear();
        p.pen(PS_SOLID, 3);
        assert!(gdi32::RoundRect(&mut p.ctx, p.dc, 4, 4, 44, 28, 12, 12));
        assert_eq!(
            p.row(15, 0..W)[..46].to_owned(),
            "...###".to_owned() + &"b".repeat(36) + "###."
        );
        assert_eq!(p.px(4, 4), '.', "the corner is round");
        assert_eq!(p.column(20, 2..8), ".###bb");
        p.clear();
        p.pen(PS_DOT, 1);
        assert!(gdi32::RoundRect(&mut p.ctx, p.dc, 4, 4, 44, 28, 12, 12));
        assert!(p.count('o') > 40 && p.count('#') > 40);
    });
}

#[test]
fn far_and_empty_lines_end_quickly() {
    test("far_and_empty_lines_end_quickly", |p| {
        const FAR: i32 = i32::MAX;
        p.pen(PS_DOT, 1);
        p.line(-FAR, 5, FAR, 5);
        assert_eq!(p.count('.'), ((H - 1) * W) as usize);
        p.clear();
        p.ext(PS_GEOMETRIC | PS_DOT | PS_ENDCAP_FLAT, 2, SOLID, &[]);
        p.line(-FAR, 5, FAR, 5);
        let on = p.count('#');
        assert!((60..=68).contains(&on), "{on} of 128 pixels");
        p.clear();
        p.pen(PS_SOLID, FAR);
        p.line(0, 0, 10, 10);
        assert_eq!(p.count('#'), (W * H) as usize);
        p.clear();
        p.pen(PS_SOLID, 9);
        p.rectangle(-FAR, -FAR, FAR, FAR);
        assert_eq!(p.count('b'), (W * H) as usize);
        p.clear();
        // A style of no length at all.
        p.ext(PS_GEOMETRIC | PS_ENDCAP_FLAT, 2, SOLID, &[]);
        p.line(10, 5, 10, 5);
        assert_eq!(p.count('.'), (W * H) as usize);
    });
}

#[test]
fn a_tie_goes_to_the_smaller_coordinate() {
    test("a_tie_goes_to_the_smaller_coordinate", |p| {
        // Halfway points of a 2 : 1 line; the same pixels up and down, left and right.
        p.pen(PS_SOLID, 1);
        p.line(2, 4, 8, 7);
        assert_eq!(
            p.rows(2..9, 4..8),
            ["##.....", "..##...", "....##.", "......."]
        );
        p.clear();
        p.line(2, 8, 8, 5);
        // (3, 7.5) is 7, not 8.
        assert_eq!(
            p.rows(2..9, 5..9),
            [".....#.", "...##..", ".##....", "#......"]
        );
    });
}

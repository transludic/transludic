// SPDX-License-Identifier: Apache-2.0
//! The rules of pens that Microsoft's pages leave open, against a recorded run:
//! testdata/pen_rules.wine.txt, whose heading explains the words of a case and the pictures. It goes on
//! from tests_pen_pictures.rs to further widths, caps, mappings and mixes. Each test carries out the
//! cases under some "==" headings on a page of 96 x 96 and names every one that comes out
//! differently, with the rows that differ.
// provenance: clean (expected values: the recording; the pages are named at each test)

use crate::{
    Ptr, RECT,
    gdi32::{self, COLORREF, GetStockObjectArg, HDC, HGDIOBJ, R2},
    kernel32::GMEM,
    test_util::{context_of, in_own_process},
};
use runtime::Context;
use std::str::SplitWhitespace;

const RECORDED: &str = include_str!("testdata/pen_rules.wine.txt");

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const ARGS: u32 = 0x3f_2000;
const OBJECT: u32 = 0x3f_3000;
const N: i32 = 96;
const UNTOUCHED: u32 = 0xcccc_cccc;

struct Page {
    ctx: Context,
    dc: HDC,
    bits: u32,
}

fn num(words: &mut SplitWhitespace) -> i32 {
    words.next().unwrap().parse().unwrap()
}

/// Style words up to the number after them: the pen's width.
fn style(words: &mut SplitWhitespace) -> (u32, i32) {
    let mut bits = 0;
    loop {
        let word = words.next().unwrap();
        bits |= match word {
            "solid" | "round" => 0,
            "dash" => 1,
            "dot" => 2,
            "dashdot" => 3,
            "dashdotdot" => 4,
            "null" => 5,
            "inside" => 6,
            "user" => 7,
            "alternate" => 8,
            "square" => 0x100,
            "flat" => 0x200,
            "bevel" => 0x1000,
            "miter" => 0x2000,
            "geometric" => 0x1_0000,
            width => return (bits, width.parse().unwrap()),
        };
    }
}

impl Page {
    fn new() -> Page {
        let mut ctx = context_of(4 << 20);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x1c_0000);
        crate::kernel32::mappings().set_limit(4 << 20);
        ctx.memory.null_page = false;
        Page {
            ctx,
            dc: HDC::null(),
            bits: 0,
        }
    }

    /// An empty page and a new DC with the red pen's and blue brush's colours.
    fn turn(&mut self) {
        let ctx = &mut self.ctx;
        let header = [40, N as u32, (-N) as u32, 32 << 16 | 1, 0, 0, 0, 0, 0, 0];
        ctx.memory.write::<[u32; 10]>(BI, header);
        let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let (bi, out) = (Ptr::new(BI), Ptr::new(BITS_OUT));
        let bmp = gdi32::CreateDIBSection(ctx, dc, bi, 0, out, 0, 0);
        assert!(!bmp.is_null());
        let white = gdi32::SelectObject(ctx, dc, bmp);
        gdi32::SetBkColor(ctx, dc, 0x00_ff00);
        let brush = gdi32::CreateSolidBrush(ctx, COLORREF(0xff_0000));
        gdi32::SelectObject(ctx, dc, brush);
        if !self.dc.is_null() {
            let old = gdi32::SelectObject(ctx, self.dc, white);
            gdi32::DeleteDC(ctx, self.dc);
            gdi32::DeleteObject(ctx, old);
        }
        self.dc = dc;
        self.bits = ctx.memory.read::<u32>(BITS_OUT);
        for i in 0..(N * N) as u32 {
            ctx.memory.write::<u32>(self.bits + i * 4, UNTOUCHED);
        }
    }

    fn select(&mut self, h: HGDIOBJ) {
        assert!(!h.is_null(), "no pen");
        gdi32::SelectObject(&mut self.ctx, self.dc, h);
    }

    fn put(&mut self, values: &[i32]) -> u32 {
        for (at, v) in (ARGS..).step_by(4).zip(values) {
            self.ctx.memory.write::<i32>(at, *v);
        }
        ARGS
    }

    fn ext(&mut self, style: u32, width: i32, brush: [i32; 3], entries: &[i32]) -> HGDIOBJ {
        let n = entries.len() as u32;
        let all: Vec<i32> = brush.iter().chain(entries).copied().collect();
        let at = self.put(&all);
        let list = if n == 0 { 0 } else { at + 12 };
        gdi32::ExtCreatePen(&mut self.ctx, style, width as u32, at, n, list)
    }

    /// A geometric flat-capped pen of `width` with a brush of `kind`, over a checkered 8 x 8 bitmap or
    /// DIB when it has a pattern: what is said of it.
    fn brush_pen(&mut self, kind: i32, width: i32) -> String {
        let checks = |k: u32| if k & 1 == 0 { 0x55 } else { 0xaa };
        let ctx = &mut self.ctx;
        let hatch = match kind {
            3 | 4 | 7 => {
                for k in 0..8 {
                    ctx.memory.write::<u16>(OBJECT + k * 2, checks(k) as u16);
                }
                gdi32::CreateBitmap(ctx, 8, 8, 1, 1, OBJECT).to_raw()
            }
            5 | 6 | 8 => {
                let memory = crate::kernel32::GlobalAlloc(ctx, GMEM::empty(), 80);
                let header = [40, 8, 8, 1 << 16 | 1, 0, 0, 0, 0, 0, 0, 0, 0xff_ffff];
                ctx.memory.write::<[u32; 12]>(memory, header);
                for k in 0..8 {
                    ctx.memory.write::<u32>(memory + 48 + k * 4, checks(k));
                }
                memory
            }
            _ => 0,
        };
        let color = if matches!(kind, 0 | 2) { 0xff } else { 0 };
        crate::kernel32::set_last_error(0xdead);
        let pen = self.ext(0x1_0200, width, [kind, color, hatch as i32], &[]);
        if pen.is_null() {
            let error = crate::kernel32::GetLastError(&mut self.ctx);
            return format!(" [no pen {error}]");
        }
        crate::guest::write_bytes(&mut self.ctx.memory, OBJECT, &[0; 48]);
        let got = gdi32::GetObjectA(&mut self.ctx, pen, 48, OBJECT);
        let [style, _, brush, color] = self.ctx.memory.read::<[u32; 4]>(OBJECT);
        self.select(pen);
        format!(" [got {got} style {style:x} brush {brush} color {color:x}]")
    }

    /// Carries out a case; what it prints, line by line (first what follows the case itself).
    fn run(&mut self, case: &str) -> Vec<String> {
        self.turn();
        let mut words = case.split_whitespace();
        let words = &mut words;
        let mut boxed = false;
        let mut said = String::new();
        while let Some(word) = words.next() {
            let dc = self.dc;
            let mut take = |n: usize| -> Vec<i32> { (0..n).map(|_| num(words)).collect() };
            match word {
                "bg" => _ = gdi32::SetBkMode(&mut self.ctx, dc, num(words)),
                "rop" => _ = gdi32::SetROP2(&mut self.ctx, dc, R2::try_from(num(words) as u32)),
                "dir" => _ = gdi32::SetArcDirection(&mut self.ctx, dc, num(words)),
                "rtl" => _ = gdi32::SetLayout(&mut self.ctx, dc, 1),
                "limit" => _ = gdi32::SetMiterLimit(&mut self.ctx, dc, num(words) as f32, 0),
                "advanced" => _ = gdi32::SetGraphicsMode(&mut self.ctx, dc, 2),
                "world" => {
                    let m: Vec<f32> = take(6).iter().map(|&v| v as f32).collect();
                    for (at, v) in (ARGS..).step_by(4).zip(m) {
                        self.ctx.memory.write::<f32>(at, v);
                    }
                    assert!(gdi32::SetWorldTransform(&mut self.ctx, dc, ARGS));
                }
                "map" => {
                    let [wx, wy, vx, vy] = take(4)[..] else {
                        unreachable!()
                    };
                    gdi32::SetMapMode(&mut self.ctx, dc, 8);
                    gdi32::SetWindowExtEx(&mut self.ctx, dc, wx, wy, 0);
                    gdi32::SetViewportExtEx(&mut self.ctx, dc, vx, vy, 0);
                }
                "hollow" => {
                    let null = Ok(GetStockObjectArg::NULL_BRUSH);
                    let brush = gdi32::GetStockObject(&mut self.ctx, null);
                    self.select(brush);
                }
                "pen" => {
                    let (bits, width) = style(words);
                    let pen = gdi32::CreatePen(&mut self.ctx, bits, width, COLORREF(0xff));
                    self.select(pen);
                }
                "ext" => {
                    let (bits, width) = style(words);
                    let n = num(words) as usize;
                    let entries: Vec<i32> = (0..n).map(|_| num(words)).collect();
                    let pen = self.ext(bits, width, [0, 0xff, 0], &entries);
                    self.select(pen);
                }
                "penbrush" => {
                    let (kind, width) = (num(words), num(words));
                    said += &self.brush_pen(kind, width);
                }
                "box" => {
                    gdi32::SetBoundsRect(&mut self.ctx, dc, Ptr::new(0), 0x5);
                    boxed = true;
                }
                "poly" => {
                    let n = num(words);
                    let points: Vec<i32> = (0..2 * n).map(|_| num(words)).collect();
                    let at = self.put(&points);
                    assert!(gdi32::Polyline(&mut self.ctx, dc, at, n));
                }
                "line" => {
                    let [x0, y0, x1, y1] = take(4)[..] else {
                        unreachable!()
                    };
                    assert!(gdi32::MoveToEx(&mut self.ctx, dc, x0, y0, Ptr::new(0)));
                    assert!(gdi32::LineTo(&mut self.ctx, dc, x1, y1));
                }
                "rect" => {
                    let [l, t, r, b] = take(4)[..] else {
                        unreachable!()
                    };
                    assert!(gdi32::Rectangle(&mut self.ctx, dc, l, t, r, b));
                }
                "round" => {
                    let [l, t, r, b, w, h] = take(6)[..] else {
                        unreachable!()
                    };
                    assert!(gdi32::RoundRect(&mut self.ctx, dc, l, t, r, b, w, h));
                }
                "arc" => {
                    let [l, t, r, b, x0, y0, x1, y1] = take(8)[..] else {
                        unreachable!()
                    };
                    assert!(gdi32::Arc(&mut self.ctx, dc, l, t, r, b, x0, y0, x1, y1));
                }
                "paintrgn" => {
                    let [l, t, r, b] = take(4)[..] else {
                        unreachable!()
                    };
                    let region = gdi32::CreateRectRgn(&mut self.ctx, l, t, r, b);
                    assert!(gdi32::PaintRgn(&mut self.ctx, dc, region));
                }
                "patblt" => {
                    let rop = u32::from_str_radix(words.next().unwrap(), 16).unwrap();
                    let [x, y, w, h] = [num(words), num(words), num(words), num(words)];
                    assert!(gdi32::PatBlt(&mut self.ctx, dc, x, y, w, h, rop));
                }
                other => panic!("what is {other:?}?"),
            }
        }
        let mut lines = vec![said];
        if boxed {
            let got = gdi32::GetBoundsRect(&mut self.ctx, self.dc, Ptr::<RECT>::new(ARGS), 1);
            let [l, t, r, b] = self.ctx.memory.read::<[i32; 4]>(ARGS);
            lines.push(format!("box {got} {l} {t} {r} {b}"));
        } else {
            lines.extend(self.picture());
        }
        lines
    }

    /// The rows of the box round the changed pixels: "y x pixels", an "=" more for each row that is like the
    /// one above it; then the pixels that have letters.
    fn picture(&self) -> Vec<String> {
        let px = |x: i32, y: i32| {
            let at = self.bits + ((y * N + x) * 4) as u32;
            self.ctx.memory.read::<u32>(at)
        };
        let changed: Vec<(i32, i32)> = (0..N)
            .flat_map(|y| (0..N).map(move |x| (x, y)))
            .filter(|&(x, y)| px(x, y) != UNTOUCHED)
            .collect();
        let (xs, ys) = (changed.iter().map(|p| p.0), changed.iter().map(|p| p.1));
        let (Some(l), Some(r)) = (xs.clone().min(), xs.max()) else {
            return vec!["nothing".to_owned()];
        };
        let (Some(t), Some(b)) = (ys.clone().min(), ys.max()) else {
            return vec!["nothing".to_owned()];
        };
        let mut odd: Vec<u32> = Vec::new();
        let mut lines: Vec<String> = Vec::new();
        let mut before = String::new();
        for y in t..=b {
            let row: String = (l..=r)
                .map(|x| match px(x, y) {
                    UNTOUCHED => '.',
                    0xff_0000 => '#',
                    0x00_ff00 => 'o',
                    0x00_00ff => 'b',
                    0 => '0',
                    0x00ff_ffff => 'w',
                    0xffff_ffff => 'W',
                    0x3333_3333 => 'n',
                    other => {
                        let i = odd.iter().position(|&v| v == other).unwrap_or_else(|| {
                            odd.push(other);
                            odd.len() - 1
                        });
                        char::from(b'A' + i as u8)
                    }
                })
                .collect();
            match lines.last_mut() {
                Some(last) if row == before => last.push('='),
                _ => lines.push(format!("{y} {l} {row}")),
            }
            before = row;
        }
        let letters = (b'A'..).zip(&odd);
        lines.extend(letters.map(|(c, v)| format!("{} {v:08x}", char::from(c))));
        lines
    }
}

/// The recorded cases, each with its heading and lines: first what follows the case itself.
fn recorded(text: &str) -> Vec<(&str, &str, Vec<&str>)> {
    let mut found: Vec<(&str, &str, Vec<&str>)> = Vec::new();
    let mut heading = "";
    for line in text
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
    {
        if let Some(h) = line.strip_prefix("== ") {
            heading = h;
        } else if let Some(case) = line.strip_prefix("case ") {
            let at = case.find(" [").unwrap_or(case.len());
            let (case, said) = case.split_at_checked(at).unwrap_or((case, ""));
            found.push((heading, case, vec![said]));
        } else if let Some((_, _, lines)) = found.last_mut() {
            lines.push(line);
        }
    }
    found
}

/// Carries out the recorded cases under `heading`; `want` makes what each must give of its case and
/// recorded lines.
fn replay(name: &str, heading: &str, want: fn(&str, &[&str]) -> Vec<String>) {
    in_own_process(&format!("{}::{name}", module_path!()), || {
        let mut page = Page::new();
        let (mut all, mut wrong) = (0, 0);
        let mut report = String::new();
        for (_, case, lines) in recorded(RECORDED).iter().filter(|c| c.0 == heading) {
            all += 1;
            let (want, got) = (want(case, lines), page.run(case));
            if got == want {
                continue;
            }
            wrong += 1;
            report += &format!("\n{case}\n");
            for line in want.iter().filter(|l| !got.contains(l)) {
                report += &format!("  recorded {line}\n");
            }
            for line in got.iter().filter(|l| !want.contains(l)) {
                report += &format!("  drawn    {line}\n");
            }
        }
        assert!(all > 0, "nothing recorded under {heading:?}");
        assert!(
            wrong == 0,
            "{heading}: {wrong} of {all} cases differ:\n{report}"
        );
    });
}

fn as_recorded(_case: &str, lines: &[&str]) -> Vec<String> {
    lines.iter().map(|&l| l.to_owned()).collect()
}

/// Microsoft leaves open which pixels a round end has, and that a line without length has none but
/// a round one's.
#[test]
fn round_ends_by_the_pixel() {
    replay("round_ends_by_the_pixel", "round ends", as_recorded);
}

/// ExtCreatePen: a geometric pen's dashes count pen widths, a user style's logical units.
#[test]
fn dashes_by_width_and_cap() {
    let heading = "dashes by width and cap";
    replay("dashes_by_width_and_cap", heading, as_recorded);
}

/// The run draws the first of a capped pen's dots and leaves out the others. A PS_DOT pen is a dotted
/// one (ExtCreatePen), so here each step of the pattern, two widths or a user style's lengths, has a dot
/// like the recorded one.
#[test]
fn capped_dots_come_at_every_step() {
    replay(
        "capped_dots_come_at_every_step",
        "dots by cap",
        |case, lines| {
            // "ext geometric dot|user cap width n entries line 4 40 90 40"
            let words: Vec<&str> = case.split_whitespace().collect();
            let width: usize = words[4].parse().unwrap();
            let step = if words[2] == "user" { 6 } else { 2 * width };
            let dots = 86 / step + 1;
            let row = |line: &&str| {
                let Some((at, dot)) = line.rsplit_once(' ') else {
                    return (*line).to_owned();
                };
                let at_mark = dot.find('=').unwrap_or(dot.len());
                let (dot, more) = dot.split_at_checked(at_mark).unwrap_or((dot, ""));
                let gap = ".".repeat(step - dot.len());
                format!("{at} {}{more}", vec![dot; dots].join(gap.as_str()))
            };
            lines.iter().map(row).collect()
        },
    );
}

/// "Geometric Wide Lines": what is left between the gaps is widened as if it had no style. A dash
/// that starts where a line ends has its cap, or its corner, there.
#[test]
fn dashes_at_a_lines_end() {
    let heading = "dashes at a line's end";
    replay("dashes_at_a_lines_end", heading, as_recorded);
}

#[test]
fn dashes_at_corners() {
    replay("dashes_at_corners", "dashes at corners", as_recorded);
}

/// A dash that starts right at a corner, on every side of a rectangle and in both directions, lines
/// that turn back and steps shorter than the pen: what a join has beyond the lines that meet there.
#[test]
fn rectangles_whose_dashes_start_at_corners() {
    let name = "rectangles_whose_dashes_start_at_corners";
    let heading = "rectangles whose dashes start at corners";
    replay(name, heading, as_recorded);
}

/// ExtCreatePen's geometric pens, a pixel wide too: the brush fills up to the outline's left and
/// top edges, which the gaps show, and each mix reaches a pixel once.
#[test]
fn a_geometric_pixels_inside() {
    let heading = "a geometric pixel's inside";
    replay("a_geometric_pixels_inside", heading, as_recorded);
}

#[test]
fn wide_dashes_and_the_inside_by_mix() {
    let heading = "wide dashes and the inside by mix";
    replay("wide_dashes_and_the_inside_by_mix", heading, as_recorded);
}

/// A width in logical units is a whole number of pixels under one scale for both axes.
#[test]
fn pens_under_one_scale() {
    replay("pens_under_one_scale", "pens under one scale", as_recorded);
}

/// SetBkMode: "does not affect lines drawn using a pen created by the ExtCreatePen function".
#[test]
fn cosmetic_pens_and_their_gaps() {
    replay("cosmetic_pens_and_their_gaps", "cosmetic pens", as_recorded);
}

/// SetArcDirection: Rectangle goes round in the DC's arc direction, in device space.
#[test]
fn the_arc_direction_under_other_mappings() {
    let name = "the_arc_direction_under_other_mappings";
    replay(name, "arc direction", as_recorded);
}

/// SetGraphicsMode: GM_ADVANCED "is required if applications want to draw rectangles that are
/// lower-right inclusive".
#[test]
fn rectangles_by_their_corners() {
    let heading = "rectangles in GM_ADVANCED";
    replay("rectangles_by_their_corners", heading, as_recorded);
}

/// CreatePen, PS_INSIDEFRAME: "the dimensions of the figure are shrunk so that it fits entirely in
/// the bounding rectangle", which the recorded pen wider than the rectangle can't.
#[test]
fn inside_frames_keep_their_width() {
    let heading = "inside frames";
    replay("inside_frames_keep_their_width", heading, as_recorded);
}

/// The same page, with a pen that comes to less than half a pixel one way (no recording: Wine's pen
/// is as wide as its x axis says).
#[test]
fn an_inside_frame_stays_in_under_an_uneven_mapping() {
    in_own_process(
        &format!(
            "{}::an_inside_frame_stays_in_under_an_uneven_mapping",
            module_path!()
        ),
        || {
            let mut page = Page::new();
            let wide = page.run("map 1 10 10 1 pen inside 1 rect 2 20 7 80");
            // (First what the calls said: nothing.)
            let rows: Vec<usize> = wide
                .iter()
                .skip(1)
                .flat_map(|l| {
                    let y: usize = l.split(' ').next().unwrap().parse().unwrap();
                    y..=y + l.matches('=').count()
                })
                .collect();
            assert_eq!(rows, [2, 3, 4, 5, 6, 7], "{wide:?}");
            let high = page.run("map 10 1 1 10 pen inside 1 rect 20 2 80 7");
            for line in high.iter().skip(1) {
                let mut words = line.split(' ').skip(1);
                let x: usize = words.next().unwrap().parse().unwrap();
                let pixels = words.next().unwrap().trim_end_matches('=');
                assert_eq!((x, pixels.len()), (2, 6), "{high:?}");
            }
            assert!(high.len() > 1);
        },
    );
}

#[test]
fn bounds_of_lines_and_rectangles() {
    replay("bounds_of_lines_and_rectangles", "bounds", as_recorded);
}

/// LOGBRUSH: "BS_PATTERN8X8: See BS_PATTERN." Microsoft leaves open that a BS_NULL brush gives a PS_NULL pen,
/// that GetObject tells the two DIB kinds as one, and which kinds are refused.
#[test]
fn pattern_pens_by_brush_style() {
    replay("pattern_pens_by_brush_style", "pattern pens", as_recorded);
}

/// GetStockObject: "Null brush (equivalent to HOLLOW_BRUSH)." PatBlt: BLACKNESS, WHITENESS and
/// DSTINVERT use no brush.
#[test]
fn a_hollow_brush_draws_nothing() {
    replay(
        "a_hollow_brush_draws_nothing",
        "a hollow brush",
        as_recorded,
    );
}

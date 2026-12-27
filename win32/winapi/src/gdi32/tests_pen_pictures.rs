// SPDX-License-Identifier: Apache-2.0
//! What pens draw, against recorded pictures: testdata/pen_pictures.wine.txt is the output of
//! deusex-web's tools/wineprobe/gdi32_pen_pictures.c, whose heading explains the words of a case and the
//! pictures. Each test carries out the recorded cases of one "==" heading and names every case that
//! comes out differently, with the rows that differ.
//!
//! Left open here, because the recording settles nothing: a predefined dotted style wider than a pixel with round
//! or square caps (the run shows its first dot alone), and the edges of slanted and curved wide
//! lines.
// provenance: clean (expected values: the recording; SetBkMode's, SetArcDirection's and LOGBRUSH's pages)

use crate::{
    Ptr, RECT,
    gdi32::{self, COLORREF, GetStockObjectArg, HDC, HGDIOBJ, R2},
    test_util::{context_of, in_own_process},
};
use runtime::Context;
use std::str::SplitWhitespace;

const RECORDED: &str = include_str!("testdata/pen_pictures.wine.txt");

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const ARGS: u32 = 0x3f_2000;
const W: i32 = 64;
const H: i32 = 32;
const RED: COLORREF = COLORREF(0x0000ff);
const GREEN: u32 = 0x00ff00;
const BLUE: COLORREF = COLORREF(0xff0000);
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
            "inside" => 6,
            "user" => 7,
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
        for i in 0..(W * H) as u32 {
            ctx.memory.write::<u32>(bits + i * 4, UNTOUCHED);
        }
        Page { ctx, dc, bits }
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

    /// The LOGBRUSH `brush` as a pen's.
    fn ext(&mut self, style: u32, width: i32, brush: [i32; 3], entries: &[i32]) {
        let n = entries.len() as u32;
        let all: Vec<i32> = brush.iter().chain(entries).copied().collect();
        let at = self.put(&all);
        let list = if n == 0 { 0 } else { at + 12 };
        let pen = gdi32::ExtCreatePen(&mut self.ctx, style, width as u32, at, n, list);
        self.select(pen);
    }

    /// Carries out a case; what it prints, line by line.
    fn run(&mut self, case: &str) -> Vec<String> {
        let mut words = case.split_whitespace();
        let words = &mut words;
        let mut boxed = false;
        while let Some(word) = words.next() {
            let dc = self.dc;
            let mut take = |n: usize| -> Vec<i32> { (0..n).map(|_| num(words)).collect() };
            match word {
                "bg" => _ = gdi32::SetBkMode(&mut self.ctx, dc, num(words)),
                "rop" => _ = gdi32::SetROP2(&mut self.ctx, dc, R2::try_from(num(words) as u32)),
                "dir" => _ = gdi32::SetArcDirection(&mut self.ctx, dc, num(words)),
                "advanced" => _ = gdi32::SetGraphicsMode(&mut self.ctx, dc, 2),
                "world" => {
                    let m: Vec<f32> = take(6).iter().map(|&v| v as f32).collect();
                    for (at, v) in (ARGS..).step_by(4).zip(m) {
                        self.ctx.memory.write::<f32>(at, v);
                    }
                    assert!(gdi32::SetWorldTransform(&mut self.ctx, dc, ARGS));
                }
                "hollow" => {
                    let null = Ok(GetStockObjectArg::NULL_BRUSH);
                    let brush = gdi32::GetStockObject(&mut self.ctx, null);
                    self.select(brush);
                }
                "pen" => {
                    let (bits, width) = style(words);
                    let pen = gdi32::CreatePen(&mut self.ctx, bits, width, RED);
                    self.select(pen);
                }
                "ext" => {
                    let (bits, width) = style(words);
                    let n = num(words) as usize;
                    let entries: Vec<i32> = (0..n).map(|_| num(words)).collect();
                    self.ext(bits, width, [0, RED.0 as i32, 0], &entries);
                }
                "pattern" | "8x8" => {
                    let width = num(words);
                    let rows = self.put(&[0x00aa_0055; 4]);
                    let bmp = gdi32::CreateBitmap(&mut self.ctx, 8, 8, 1, 1, rows);
                    let kind = if word == "8x8" { 7 } else { 3 };
                    self.ext(0x1_0200, width, [kind, 0, bmp.to_raw() as i32], &[]);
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
                other => panic!("what is {other:?}?"),
            }
        }
        if boxed {
            let got = gdi32::GetBoundsRect(&mut self.ctx, self.dc, Ptr::<RECT>::new(ARGS), 1);
            let [l, t, r, b] = self.ctx.memory.read::<[i32; 4]>(ARGS);
            return vec![format!("box {got} {l} {t} {r} {b}")];
        }
        self.picture()
    }

    fn px(&self, x: i32, y: i32) -> char {
        let at = self.bits + ((y * W + x) * 4) as u32;
        match self.ctx.memory.read::<u32>(at) {
            UNTOUCHED => '.',
            0xff_0000 => '#',
            0x00_ff00 => 'o',
            0x00_00ff => 'b',
            0 => '0',
            0x00ff_ffff => 'w',
            0xffff_ffff => 'W',
            0x3333_3333 => 'n',
            _ => '?',
        }
    }

    /// The rows of the box round the changed pixels: "y x pixels".
    fn picture(&self) -> Vec<String> {
        let changed: Vec<(i32, i32)> = (0..H)
            .flat_map(|y| (0..W).map(move |x| (x, y)))
            .filter(|&(x, y)| self.px(x, y) != '.')
            .collect();
        let xs = changed.iter().map(|p| p.0);
        let ys = changed.iter().map(|p| p.1);
        let (Some(l), Some(r)) = (xs.clone().min(), xs.max()) else {
            return vec!["nothing".to_owned()];
        };
        let (Some(t), Some(b)) = (ys.clone().min(), ys.max()) else {
            return vec!["nothing".to_owned()];
        };
        (t..=b)
            .map(|y| {
                let row: String = (l..=r).map(|x| self.px(x, y)).collect();
                format!("{y} {l} {row}")
            })
            .collect()
    }
}

/// The recorded cases under `heading`, each with its lines.
fn recorded(heading: &str) -> Vec<(&'static str, Vec<&'static str>)> {
    let mut found = Vec::new();
    let mut here = false;
    for line in RECORDED.lines().filter(|l| !l.starts_with('#')) {
        if let Some(h) = line.strip_prefix("== ") {
            here = h == heading;
        } else if let Some(case) = line.strip_prefix("case ").filter(|_| here) {
            found.push((case, Vec::new()));
        } else if let Some((_, lines)) = found.last_mut().filter(|_| here) {
            lines.push(line);
        }
    }
    assert!(!found.is_empty(), "nothing recorded under {heading:?}");
    found
}

/// A picture's line as it is.
fn whole(line: &str) -> Option<String> {
    Some(line.to_owned())
}

/// Row 1 of the screen, the top of the recorded arcs: how many pixels are left out between its first and its last.
fn holes(line: &str) -> Option<String> {
    let (_, row) = line.strip_prefix("1 ")?.split_once(' ')?;
    let holes = row.trim_matches('.').matches('.').count();
    Some(format!("row 1: {holes} left out"))
}

/// Rows 4 and 24, the middles of a rectangle's upper and lower edge, away from its corners.
fn edges(line: &str) -> Option<String> {
    let (y, rest) = line.split_once(' ')?;
    let (x, row) = rest.split_once(' ')?;
    let from = 8 - x.parse::<usize>().ok()?;
    ["4", "24"]
        .contains(&y)
        .then(|| format!("{y} 8 {}", &row[from..from + 32]))
}

/// Runs the recorded cases under `heading`: what `view` gives of each line must be as recorded.
fn replay(name: &str, heading: &str, view: fn(&str) -> Option<String>) {
    in_own_process(&format!("{}::{name}", module_path!()), || {
        let cases = recorded(heading);
        let mut wrong = 0;
        let mut report = String::new();
        for (case, want) in &cases {
            let got = Page::new().run(case);
            let got: Vec<String> = got.iter().filter_map(|l| view(l)).collect();
            let want: Vec<String> = want.iter().filter_map(|l| view(l)).collect();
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
        assert!(
            wrong == 0,
            "{heading}: {wrong} of {} cases differ:\n{report}",
            cases.len()
        );
    });
}

/// Microsoft, SetBkMode: "SetBkMode does not affect lines drawn using a pen created by the
/// ExtCreatePen function."
#[test]
fn an_extcreatepen_line_leaves_its_gaps_alone() {
    replay(
        "an_extcreatepen_line_leaves_its_gaps_alone",
        "gaps of cosmetic pens",
        whole,
    );
}

#[test]
fn geometric_dashes_keep_their_gaps_with_every_cap() {
    replay(
        "geometric_dashes_keep_their_gaps_with_every_cap",
        "geometric dashes by cap",
        whole,
    );
}

#[test]
fn round_ends_are_even_on_all_sides() {
    replay("round_ends_are_even_on_all_sides", "round ends", whole);
}

/// Microsoft, SetArcDirection: Rectangle is among the functions it applies to.
#[test]
fn rectangle_follows_the_arc_direction() {
    replay(
        "rectangle_follows_the_arc_direction",
        "the arc direction of a rectangle",
        whole,
    );
}

#[test]
fn a_wide_dashed_rectangle_follows_the_arc_direction() {
    replay(
        "a_wide_dashed_rectangle_follows_the_arc_direction",
        "the arc direction of a wide dashed rectangle",
        edges,
    );
}

#[test]
fn rectangles_in_advanced_mode() {
    replay(
        "rectangles_in_advanced_mode",
        "rectangles in GM_ADVANCED",
        whole,
    );
}

#[test]
fn bounds_of_shapes_with_wide_pens() {
    replay("bounds_of_shapes_with_wide_pens", "bounds of shapes", whole);
}

/// Microsoft, LOGBRUSH: "BS_PATTERN8X8: See BS_PATTERN."
#[test]
fn an_8x8_pattern_pen_draws_its_pattern() {
    replay(
        "an_8x8_pattern_pen_draws_its_pattern",
        "pattern pens",
        whole,
    );
}

/// The recording has the arc and the whole ellipse it is part of without a hole. How wide a curve
/// is, is left open.
#[test]
fn the_top_of_a_wide_arc_has_no_hole() {
    replay("the_top_of_a_wide_arc_has_no_hole", "wide arcs", holes);
}

/// Microsoft, GetStockObject: NULL_BRUSH is the same as HOLLOW_BRUSH.
#[test]
fn a_hollow_brush_leaves_the_inside_alone_in_every_mix() {
    replay(
        "a_hollow_brush_leaves_the_inside_alone_in_every_mix",
        "a hollow brush under other mixes",
        whole,
    );
}

// provenance: clean (recorded runs of gdip_rev.c under Wine 12.0-rc1 (gdip_rev.wine.txt, builtin gdiplus.dll))
//! Picture files, read as gdip_rev.c reads them: which pixel format each one gets, its pixels,
//! and how large it is drawn at its own size. The files are small ones made for the probe
//! (comctl32/testdata/gdip_rev.files.txt). The rows come from the 32-bit recording; the 64-bit one
//! (gdip_rev.w64.wine.txt) differs only in the lines that name the DLLs.

use super::OK;
use super::format;
use super::tests_replay::Probe;
use crate::test_util::in_own_process;

const OUT: u32 = 0x40_0000;
const OUT2: u32 = 0x40_0010;
const NUM: u32 = 0x40_0030;
const BD: u32 = 0x40_0100;
const RECT_AT: u32 = 0x40_0200;
const PAL: u32 = 0x40_1000;

const ARGB: u32 = 0x26_200a;
const NEAREST: i32 = 5;

/// A recording and the files.h of its probe.
#[derive(Clone, Copy)]
pub(super) struct Recorded {
    pub text: &'static str,
    pub files: &'static str,
}

pub(super) const REV: Recorded = Recorded {
    text: include_str!("../comctl32/testdata/gdip_rev.wine.txt"),
    files: include_str!("../comctl32/testdata/gdip_rev.files.txt"),
};

impl Recorded {
    /// The rest of the line that starts with `title`, and the indented lines below it.
    pub fn at(self, title: &str) -> (&'static str, Vec<&'static str>) {
        let mut lines = self.text.lines();
        let rest = lines
            .find_map(|l| l.strip_prefix(title))
            .unwrap_or_else(|| panic!("not recorded: {title}"));
        let below = lines
            .take_while(|l| l.starts_with(' '))
            .map(str::trim)
            .collect();
        (rest.trim(), below)
    }

    /// The bytes of a picture file.
    pub fn file(self, name: &str) -> Vec<u8> {
        let marker = format!(" {name}[] = {{");
        let (_, body) = self.files.split_once(&marker).expect("no such array");
        let (body, _) = body.split_once('}').expect("an array's end");
        body.split(',')
            .map(|v| v.trim().parse().expect("a byte"))
            .collect()
    }
}

/// The widths of caller this build has.
pub(super) fn widths() -> &'static [bool] {
    if cfg!(feature = "x64") {
        &[false, true]
    } else {
        &[false]
    }
}

pub(super) fn load(p: &mut Probe, from: Recorded, name: &str) -> u64 {
    let bytes = from.file(name);
    let stream = p.stream(&bytes, 0);
    p.preset(OUT);
    assert_eq!(p.from_stream(stream, OUT), OK, "{name}");
    p.handle(OUT)
}

/// "<w> x <h> format <format> palette size <size> flags <flags> count <count>: <4 entries>".
fn info(p: &mut Probe, image: u64) -> String {
    p.width(image, NUM);
    p.height(image, NUM + 4);
    p.pixel_format(image, NUM + 8);
    p.palette_size(image, NUM + 12);
    let [w, h, format, size] = [0, 4, 8, 12].map(|o| p.r32(NUM + o));
    p.fill(PAL, 1200, 0);
    p.palette(image, PAL, size as i32);
    let count = p.r32(PAL + 4);
    let flags = p.r32(PAL);
    let entries: String = (0..count.min(4))
        .map(|i| format!(" {:08x}", p.r32(PAL + 8 + 4 * i)))
        .collect();
    format!(
        "{w} x {h} format {format:x} palette size {size} flags {flags:x} count {count}:{entries}"
    )
}

/// The first `count` pixels of row `y` as ARGB.
pub(super) fn row(p: &mut Probe, image: u64, count: u32, y: u32) -> Vec<u32> {
    p.rect([0, y as i32, count as i32, 1]);
    p.poison_data(0);
    assert_eq!(p.lock(image, RECT_AT, 1, ARGB, BD), OK);
    let scan0 = p.data().4 as u32;
    let pixels = (0..count).map(|x| p.r32(scan0 + 4 * x)).collect();
    p.unlock(image, BD);
    pixels
}

fn text(y: u32, pixels: &[u32]) -> String {
    let pixels: String = pixels.iter().map(|v| format!(" {v:08x}")).collect();
    format!("row {y}:{pixels}")
}

/// Size, format and first row of the files `names`; for an indexed picture the palette too.
pub(super) fn same_as_recorded(from: Recorded, names: &[&str]) {
    for &wide in widths() {
        let mut p = Probe::new(wide);
        for name in names {
            let (status, below) = from.at(&format!("file {name}:"));
            assert_eq!(status, "0", "{name}");
            let image = load(&mut p, from, name);
            let got = info(&mut p, image);
            let indexed = below[0].contains("format 30");
            let what = |line: &str| {
                let end = if indexed {
                    line.len()
                } else {
                    line.find(" palette").unwrap_or(0)
                };
                line[..end].to_string()
            };
            assert_eq!(what(&got), what(below[0]), "{name}, 64-bit caller {wide}");
            let width = p.r32(NUM);
            let pixels = row(&mut p, image, width, 0);
            assert_eq!(text(0, &pixels), below[1], "{name}, 64-bit caller {wide}");
            assert_eq!(p.dispose(image), OK);
        }
    }
}

/// How far a picture reaches when it is drawn at its own size, nearest pixel, on a 16 x 12
/// bitmap; and the first 12 pixels of row 0.
pub(super) fn own_size(p: &mut Probe, from: Recorded, name: &str) -> (String, String) {
    let image = load(p, from, name);
    p.preset(OUT);
    assert_eq!(p.create(16, 12, 0, ARGB, 0, OUT), OK);
    let onto = p.handle(OUT);
    p.preset(OUT2);
    assert_eq!(p.graphics_of(onto, OUT2), OK);
    let g = p.handle(OUT2);
    assert_eq!(p.interpolation(g, NEAREST), OK);
    let status = p.draw(g, image, 0, 0);
    let across = row(p, onto, 16, 0);
    let wide = across.iter().filter(|&&v| v != 0).count();
    let high = (0..12).filter(|&y| row(p, onto, 1, y)[0] != 0).count();
    p.delete_graphics(g);
    p.dispose(image);
    p.dispose(onto);
    (
        format!("{status}, covers {wide} x {high}"),
        text(0, &across[..12]),
    )
}

/// (p1, p4 and p8 are the same palettes without transparency.) Wine's image.c,
/// test_png_color_formats, expects the same of Windows for 1, 4 and 8 bits.
#[test]
fn a_png_palette_with_transparency_is_read_as_32_bits() {
    let test = concat!(
        module_path!(),
        "::a_png_palette_with_transparency_is_read_as_32_bits"
    );
    in_own_process(test, || {
        same_as_recorded(REV, &["p1", "p4", "p8", "p1t", "p8t"]);
    });
}

/// Wine's image.c, test_png_color_formats, expects the same of Windows.
#[test]
fn a_png_palette_of_2_bits_is_read_as_32_bits() {
    let test = concat!(
        module_path!(),
        "::a_png_palette_of_2_bits_is_read_as_32_bits"
    );
    in_own_process(test, || same_as_recorded(REV, &["p2"]));
}

/// 8-bit grey is ARGB, 1-bit grey has a palette of black and white. Wine's image.c,
/// test_png_color_formats, expects the same of Windows.
#[test]
fn a_png_of_1_bit_grey_is_indexed() {
    let test = concat!(module_path!(), "::a_png_of_1_bit_grey_is_indexed");
    in_own_process(test, || same_as_recorded(REV, &["g8", "g1"]));
}

/// The recording says 0x10300c, 48 bits; Wine's image.c, test_png_color_formats, marks that as
/// a difference from Windows, which reads the file as ARGB. So the format here is Windows'.
#[test]
fn a_png_of_16_bit_channels_is_read_as_32_bits() {
    let test = concat!(
        module_path!(),
        "::a_png_of_16_bit_channels_is_read_as_32_bits"
    );
    in_own_process(test, || {
        for &wide in widths() {
            let mut p = Probe::new(wide);
            let image = load(&mut p, REV, "rgb16");
            assert_eq!(p.pixel_format(image, NUM), OK);
            assert_eq!(p.r32(NUM), ARGB, "64-bit caller {wide}");
        }
    });
}

#[test]
fn a_grey_jpeg_is_indexed_with_a_grey_palette() {
    let test = concat!(
        module_path!(),
        "::a_grey_jpeg_is_indexed_with_a_grey_palette"
    );
    in_own_process(test, || {
        let (_, below) = REV.at("file jpg_grey:");
        for &wide in widths() {
            let mut p = Probe::new(wide);
            let image = load(&mut p, REV, "jpg_grey");
            assert_eq!(info(&mut p, image), below[0], "64-bit caller {wide}");
            // Decoders may round differently: recorded is 5a in every channel.
            for v in row(&mut p, image, 8, 0) {
                let near = format::split(v)
                    .into_iter()
                    .zip(format::split(0xff5a_5a5a))
                    .all(|(a, b)| a.abs_diff(b) <= 3);
                assert!(near, "{v:08x}");
            }
        }
    });
}

/// A colour table of 2 entries, and indices 0, 1, 2 and 200.
#[test]
fn an_index_beyond_the_colour_table_is_transparent() {
    let test = concat!(
        module_path!(),
        "::an_index_beyond_the_colour_table_is_transparent"
    );
    in_own_process(test, || same_as_recorded(REV, &["b8out"]));
}

/// 9 x 6 at 72 dots an inch on a 96-dpi bitmap; 8 x 8 without a density.
#[test]
fn a_jpeg_is_drawn_at_the_size_its_density_gives() {
    let test = concat!(
        module_path!(),
        "::a_jpeg_is_drawn_at_the_size_its_density_gives"
    );
    in_own_process(test, || {
        for &wide in widths() {
            let mut p = Probe::new(wide);
            for name in ["jpg_nodpi", "jpg_colour_72"] {
                let (want, _) = REV.at(&format!("own size {name}:"));
                let (got, _) = own_size(&mut p, REV, name);
                assert_eq!(got, want, "{name}, 64-bit caller {wide}");
            }
        }
    });
}

/// 5 pixels at 72 dots an inch are 6.67 pixels at 96: which of them each pixel shows.
#[test]
fn an_own_size_that_is_no_whole_number_is_not_rounded() {
    let test = concat!(
        module_path!(),
        "::an_own_size_that_is_no_whole_number_is_not_rounded"
    );
    in_own_process(test, || {
        let (want, below) = REV.at("own size rgb8_72:");
        for &wide in widths() {
            let mut p = Probe::new(wide);
            let (got, first) = own_size(&mut p, REV, "rgb8_72");
            assert_eq!(
                (got.as_str(), first.as_str()),
                (want, below[0]),
                "64-bit caller {wide}"
            );
        }
    });
}

/// Pictures at 72 dpi drawn at their own size with the default, bilinear mode, whose ends lie
/// between two pixels: which pixels are touched, exactly, and their colours within 2.
#[test]
fn an_own_size_ends_at_the_nearest_pixel() {
    const EDGE: Recorded = Recorded {
        text: include_str!("../comctl32/testdata/gdip_edge.wine.txt"),
        files: include_str!("../comctl32/testdata/gdip_edge.files.txt"),
    };
    let test = concat!(module_path!(), "::an_own_size_ends_at_the_nearest_pixel");
    in_own_process(test, || {
        for &wide in widths() {
            let mut p = Probe::new(wide);
            for (title, name, at) in [
                ("bilinear own size rgb8_72:", "rgb8_72", 0),
                ("bilinear own size 4 x 2 at 1, 1:", "p2835", 1),
            ] {
                let (status, rows) = EDGE.at(title);
                assert_eq!((status, rows.len()), ("0", 6));
                let image = load(&mut p, EDGE, name);
                p.preset(OUT);
                assert_eq!(p.create(12, 6, 0, ARGB, 0, OUT), OK);
                let onto = p.handle(OUT);
                p.preset(OUT2);
                assert_eq!(p.graphics_of(onto, OUT2), OK);
                let g = p.handle(OUT2);
                assert_eq!(p.draw(g, image, at, at), OK);
                for (y, want) in (0u32..).zip(rows) {
                    let got = row(&mut p, onto, 12, y);
                    let want: Vec<u32> = want
                        .split_whitespace()
                        .skip(2)
                        .map(|v| u32::from_str_radix(v, 16).expect("a pixel"))
                        .collect();
                    let alike = |(&g, &w): (&u32, &u32)| {
                        (g == 0) == (w == 0)
                            && g.to_le_bytes()
                                .into_iter()
                                .zip(w.to_le_bytes())
                                .all(|(g, w)| g.abs_diff(w) <= 2)
                    };
                    assert!(
                        want.len() == 12 && got.iter().zip(&want).all(alike),
                        "{title} row {y}, 64-bit caller {wide}: {got:08x?}, recorded {want:08x?}"
                    );
                }
                p.delete_graphics(g);
                p.dispose(image);
                p.dispose(onto);
            }
        }
    });
}

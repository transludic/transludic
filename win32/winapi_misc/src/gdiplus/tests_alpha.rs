// provenance: clean (recorded runs of gdip_rev.c under Wine 12.0-rc1 (gdip_rev.wine.txt, builtin gdiplus.dll))
//! Drawing on a DC that holds a 32-bit DIB section: all four bytes of its pixels, as a program
//! needs them that hands the DC to UpdateLayeredWindow.

use super::OK;
use super::tests_pictures::{REV, Recorded, widths};
use super::tests_replay::Probe;
use crate::gdi32::{self, HDC};
use crate::test_util::in_own_process;

const OUT: u32 = 0x40_0000;
const OUT2: u32 = 0x40_0010;
const IP: u32 = 0x40_4000;
const BI: u32 = 0x40_5000;
const PPV: u32 = 0x40_6000;

const ARGB: u32 = 0x26_200a;

/// The DIB section is 6 x 3, top-down.
const WIDTH: u32 = 6;
const HEIGHT: u32 = 3;

/// A DC with the DIB section in it, and where its pixels are.
pub(super) fn dib_dc(p: &mut Probe) -> (HDC, u32) {
    assert!(super::hbitmap::write_header(
        &mut p.ctx,
        BI,
        (WIDTH, HEIGHT),
        32,
        0
    ));
    let dc = gdi32::CreateCompatibleDC(&mut p.ctx, HDC::null());
    let hb = gdi32::CreateDIBSection(
        &mut p.ctx,
        dc,
        crate::Ptr::new(BI),
        0,
        crate::Ptr::new(PPV),
        0,
        0,
    );
    assert!(!dc.is_null() && !hb.is_null());
    gdi32::SelectObject(&mut p.ctx, dc, hb);
    (dc, p.r32(PPV))
}

/// ff102030, 80ff0000 and 00ffffff, one row; the program's own pixels.
pub(super) fn three_pixels(p: &mut Probe) -> u64 {
    for (i, v) in (0u32..).zip([0xff10_2030, 0x80ff_0000, 0x00ff_ffff]) {
        p.w32(IP + 4 * i, v);
    }
    p.preset(OUT);
    assert_eq!(p.create(3, 1, 12, ARGB, IP, OUT), OK);
    p.handle(OUT)
}

pub(super) fn paint(p: &mut Probe, pixels: u32, under: u32) {
    for i in 0..WIDTH * HEIGHT {
        p.w32(pixels + 4 * i, under);
    }
}

pub(super) fn same_pixels(p: &Probe, pixels: u32, from: Recorded, title: &str) {
    let (_, below) = from.at(title);
    for y in 0..HEIGHT {
        let line: Vec<String> = (0..WIDTH)
            .map(|x| format!("{:08x}", p.r32(pixels + 4 * (y * WIDTH + x))))
            .collect();
        assert_eq!(
            line.join(" "),
            below[y as usize],
            "{title}, row {y}, 64-bit caller {}",
            p.wide
        );
    }
}

#[test]
fn drawing_on_a_dib_section_sets_the_alpha_byte() {
    let test = concat!(
        module_path!(),
        "::drawing_on_a_dib_section_sets_the_alpha_byte"
    );
    in_own_process(test, || {
        for &wide in widths() {
            let mut p = Probe::new(wide);
            let (dc, pixels) = dib_dc(&mut p);
            let image = three_pixels(&mut p);
            p.preset(OUT2);
            assert_eq!(p.from_hdc(u64::from(dc.to_raw()), OUT2), OK);
            let g = p.handle(OUT2);
            for under in [0, 0xff64_6464] {
                paint(&mut p, pixels, under);
                assert_eq!(p.draw(g, image, 1, 1), OK);
                let title = format!("draw on a DC over {under:08x}:");
                same_pixels(&p, pixels, REV, &title);
            }
        }
    });
}

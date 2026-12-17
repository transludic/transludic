//! SetPixel at every DIB depth. The checks are Wine's dlls/gdi32/tests/dib.c draw_graphics
//! (lines 2672-2706): for each ROP2, SetPixel's return value is the colour GetPixel reads back
//! from the pixel the same colour set under R2_COPYPEN, for DIBINDEX, PALETTEINDEX, RGB and
//! PALETTERGB colours. The fixed expected values are Wine's dlls/win32u/dibdrv results
//! (get_pixel_color then pixel_to_colorref_*): a palette DIB's nearest table entry, a 5-5-5
//! pixel's fields widened, black for DIBINDEX without a colour table.
// provenance: wine-data dlls/gdi32/tests/dib.c draw_graphics (ported checks: attribution only)

use runtime::Context;

use crate::{Ptr, gdi32};

const BUF: u32 = 0x3f_0000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A memory DC with a 16 x `h` DIB section (negative `h`: top-down) of `bpp` bits selected,
/// its header followed by `table` (colour table, or BI_BITFIELDS masks).
fn dib(ctx: &mut Context, h: i32, bpp: u16, compression: u32, table: &[u32]) -> gdi32::HDC {
    let mut bi = Vec::new();
    for v in [40u32, 16, h as u32] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&bpp.to_le_bytes());
    let used = if compression == 3 {
        0
    } else {
        table.len() as u32
    };
    for v in [compression, 0, 0, 0, used, 0] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    for v in table {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &bi));
    let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x800), 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    dc
}

const ROPS: [gdi32::R2; 16] = [
    gdi32::R2::COPYPEN,
    gdi32::R2::MERGEPENNOT,
    gdi32::R2::MERGEPEN,
    gdi32::R2::WHITE,
    gdi32::R2::BLACK,
    gdi32::R2::NOTMERGEPEN,
    gdi32::R2::MASKNOTPEN,
    gdi32::R2::NOTCOPYPEN,
    gdi32::R2::MASKPENNOT,
    gdi32::R2::NOT,
    gdi32::R2::XORPEN,
    gdi32::R2::NOTMASKPEN,
    gdi32::R2::MASKPEN,
    gdi32::R2::NOTXORPEN,
    gdi32::R2::NOP,
    gdi32::R2::MERGENOTPEN,
];

/// dib.c draw_graphics's loop for colour `c` in column `x`: row 0 set under R2_COPYPEN, rows
/// 1.. under the other ROP2s, each SetPixel answering what GetPixel reads at row 0.
fn check_rops(ctx: &mut Context, dc: gdi32::HDC, x: i32, c: u32) -> u32 {
    let mut first = None;
    for (j, rop) in (0..).zip(ROPS) {
        gdi32::SetROP2(ctx, dc, Ok(rop));
        let s = gdi32::SetPixel(ctx, dc, x, j, gdi32::COLORREF(c)).0;
        let g = gdi32::GetPixel(ctx, dc, x, 0);
        assert_eq!(s, g, "colour {c:08x} rop {rop:?}");
        first.get_or_insert(s);
    }
    gdi32::SetROP2(ctx, dc, Ok(gdi32::R2::COPYPEN));
    first.unwrap_or(0)
}

const fn dibindex(i: u32) -> u32 {
    0x10ff_0000 | i
}

#[test]
fn set_pixel_answers_what_get_pixel_reads() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_pixel_answers_what_get_pixel_reads"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let colours = [
                dibindex(1),
                dibindex(3),
                0x0100_0002, // PALETTEINDEX(2)
                0x0012_3456,
                0x0200_80c0, // PALETTERGB
                0x00ff_ffff,
            ];
            let gray4: Vec<u32> = (0..4u32).map(|i| i * 0x0055_5555).collect();
            let formats: Vec<(i32, u16, u32, Vec<u32>)> = vec![
                (16, 32, 0, vec![]),
                (-16, 32, 3, vec![0x3ff0_0000, 0x000f_fc00, 0x0000_03ff]),
                (16, 24, 0, vec![]),
                (16, 16, 0, vec![]),
                (16, 16, 3, vec![0x0f00, 0x00f0, 0x000f]),
                (16, 8, 0, gray4.clone()),
                (-16, 4, 0, gray4.clone()),
                (16, 1, 0, vec![0, 0x00ff_ffff]),
            ];
            for (h, bpp, compression, table) in &formats {
                let dc = dib(ctx, *h, *bpp, *compression, table);
                for (x, &c) in (0..).zip(&colours) {
                    check_rops(ctx, dc, x, c);
                }
            }

            // Fixed values (dibdrv: get_pixel_color, pixel_to_colorref).
            let dc = dib(ctx, 16, 32, 0, &[]);
            assert_eq!(
                check_rops(ctx, dc, 0, dibindex(1)),
                0,
                "no colour table: black"
            );
            assert_eq!(check_rops(ctx, dc, 1, 0x0012_3456), 0x0012_3456);
            let dc = dib(ctx, 16, 16, 0, &[]);
            // 5-5-5: R 0x56 -> 0x0a -> 0x52, G 0x34 -> 0x06 -> 0x31, B 0x12 -> 0x02 -> 0x10.
            assert_eq!(check_rops(ctx, dc, 0, 0x0012_3456), 0x0010_3152);
            let dc = dib(ctx, 16, 8, 0, &gray4);
            assert_eq!(check_rops(ctx, dc, 0, dibindex(2)), 0x00aa_aaaa);
            assert_eq!(
                check_rops(ctx, dc, 1, 0x0060_6060),
                0x0055_5555,
                "nearest entry"
            );
            assert_eq!(
                check_rops(ctx, dc, 2, dibindex(9)),
                0,
                "index past the table: 0"
            );
        },
    );
}

/// A screen DC (CreateDC("DISPLAY")) has a 1x1 bitmap without pixels behind it here: SetPixel
/// answers the colour, as Wine's NtGdiSetPixel does on the screen (a 32-bit display surface:
/// the RGB colour itself), and writes nothing, guest address 0 included. Review of 3246d39f:
/// it answered black for every colour and wrote through address 0 at (0, 0).
#[test]
fn set_pixel_on_a_screen_dc() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_pixel_on_a_screen_dc"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            crate::guest::write_bytes(&mut ctx.memory, BUF, b"DISPLAY\0");
            let screen = gdi32::CreateDCA(ctx, BUF, 0, 0, 0);
            assert!(!screen.is_null());
            crate::guest::write_bytes(&mut ctx.memory, 0, &[0x5a; 16]);
            for c in [0x0012_3456, 0x00ff_ffff, 0] {
                let got = gdi32::SetPixel(ctx, screen, 0, 0, gdi32::COLORREF(c));
                assert_eq!(got.0, c);
            }
            assert_eq!(
                crate::guest::bytes(&ctx.memory, 0, 16),
                Some(&[0x5a; 16][..])
            );
        },
    );
}

/// dibdrv_SetPixel draws only where the clip region allows (get_clipped_rects of the pixel's
/// 1x1 rectangle) and answers the colour either way; a monochrome DDB maps colours through
/// black and white (get_dib_color_table's default at 1 bpp; rgb_to_pixel_colortable: 0x808080
/// is nearer white, 0x7f7f7f black).
#[test]
fn set_pixel_clip_and_mono() {
    crate::test_util::in_own_process(concat!(module_path!(), "::set_pixel_clip_and_mono"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let c = |v: u32| gdi32::COLORREF(v);
        let dc = dib(ctx, -16, 32, 0, &[]);
        let rgn = gdi32::CreateRectRgn(ctx, 2, 2, 4, 4);
        assert_ne!(gdi32::SelectClipRgn(ctx, dc, rgn), 0);
        assert_eq!(
            gdi32::SetPixel(ctx, dc, 1, 1, c(0x00ab_cdef)).0,
            0x00ab_cdef
        );
        assert_eq!(
            gdi32::SetPixel(ctx, dc, 3, 3, c(0x00ab_cdef)).0,
            0x00ab_cdef
        );
        // Wine: dlls/win32u/clipping.c NtGdiExtSelectClipRgn: no region, RGN_COPY: SIMPLEREGION.
        assert_eq!(gdi32::SelectClipRgn(ctx, dc, gdi32::HGDIOBJ::null()), 2);
        assert_eq!(
            gdi32::GetPixel(ctx, dc, 1, 1),
            0,
            "outside the clip: untouched"
        );
        assert_eq!(gdi32::GetPixel(ctx, dc, 3, 3), 0x00ab_cdef);

        // bitmap.c test_mono_bitmap: a 16x16 1-bpp DDB in a memory DC; the expected values
        // are its get_nearest (bitmap.c:1625: black or white by the nearer).
        let mono = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
        let hbm = gdi32::CreateBitmap(ctx, 16, 16, 1, 1, 0);
        assert!(!hbm.is_null());
        gdi32::SelectObject(ctx, mono, hbm);
        assert_eq!(
            gdi32::SetPixel(ctx, mono, 0, 0, c(0x0080_8080)).0,
            0x00ff_ffff
        );
        assert_eq!(gdi32::SetPixel(ctx, mono, 0, 0, c(0x007f_7f7f)).0, 0);
    });
}

/// A new memory DC's 1x1 default bitmap (no pixels here) is monochrome: dibdrv_SetPixel
/// answers get_pixel_color(FALSE) then pixel_to_colorref, so black or white by the nearer
/// (rgb_to_pixel_colortable over get_dib_color_table's 1-bpp default), not the colour asked
/// for; nothing is written, guest address 0 included. It answered the raw RGB colour.
#[test]
fn set_pixel_on_a_new_memory_dc() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_pixel_on_a_new_memory_dc"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            assert!(!dc.is_null());
            crate::guest::write_bytes(&mut ctx.memory, 0, &[0x5a; 16]);
            for (c, want) in [
                (0x0080_8080, 0x00ff_ffff),
                (0x007f_7f7f, 0),
                (0x0012_3456, 0),
                (0x00ff_ffff, 0x00ff_ffff),
                (0x00c0_d0e0, 0x00ff_ffff),
                (dibindex(1), 0x00ff_ffff),
                (dibindex(2), 0),
            ] {
                let got = gdi32::SetPixel(ctx, dc, 0, 0, gdi32::COLORREF(c));
                assert_eq!(got.0, want, "SetPixel({c:#x})");
            }
            assert_eq!(
                crate::guest::bytes(&ctx.memory, 0, 16),
                Some(&[0x5a; 16][..])
            );
        },
    );
}

/// A window DC got before the host window exists (user32 new_window_dc: a memory DC with the
/// window's hwnd and the 1x1 placeholder bitmap, no pixels) draws to the screen in Wine, a
/// 32-bit display surface: SetPixel answers the colour itself (dlls/win32u/dibdrv/graphics.c
/// dibdrv_SetPixel -> pixel_to_colorref of an 8-8-8 pixel), not the black/white of a new memory
/// DC's 1x1 mono bitmap. Review of gdisetpx fa3d1767: it answered 0 for RGB(0x12, 0x34, 0x56).
#[test]
fn set_pixel_on_a_window_dc_before_the_host_window() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::set_pixel_on_a_window_dc_before_the_host_window"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = crate::user32::new_window_dc(ctx, 0x2_0040);
            assert!(!hdc.is_null());
            crate::guest::write_bytes(&mut ctx.memory, 0, &[0x5a; 16]);
            for c in [0x0056_3412, 0x0012_3456, 0x00ff_ffff, 0] {
                let got = gdi32::SetPixel(ctx, hdc, 0, 0, gdi32::COLORREF(c));
                assert_eq!(got.0, c, "{c:#x}");
            }
            assert_eq!(
                crate::guest::bytes(&ctx.memory, 0, 16),
                Some(&[0x5a; 16][..])
            );
        },
    );
}

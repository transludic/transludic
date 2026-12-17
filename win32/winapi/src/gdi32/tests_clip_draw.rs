//! Drawing clipped to a DC's clip region (draw_clip.rs): PatBlt, BitBlt, SetPixel, LineTo and
//! ExtTextOut leave every pixel outside the region alone. Expected values are Wine's dibdrv
//! worked by hand: each primitive writes only get_clipped_rects of its rectangle and the DC's
//! region (dlls/win32u/dibdrv/dc.c), with the pixel values of dibdrv/primitives.c
//! colorref_to_pixel_888 and solid_rects_32 / copy_rect_32 for a 32-bit BI_RGB DIB section;
//! dibdrv_SetPixel still returns the colour when the pixel is clipped, and LineTo moves the
//! current position either way (dlls/gdi32/painting.c LineTo).

use runtime::Context;

use crate::{
    POINT, Ptr,
    gdi32::{self, COLORREF, HDC},
};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const PT_OUT: u32 = 0x3f_1100;
const RECT_IN: u32 = 0x3f_1200;
const FACE: u32 = 0x3f_1300;
const PATCOPY: u32 = 0x00f0_0021;
const SRCCOPY: u32 = 0x00cc_0020;
const ETO_OPAQUE: u32 = 2;
const W: i32 = 8;
/// colorref_to_pixel_888 of RGB(255, 0, 0) in a BI_RGB 32-bit DIB (B, G, R, X bytes).
const RED: u32 = 0x00ff_0000;
const WHITE: u32 = 0x00ff_ffff;
const BLUE: u32 = 0x0000_00ff;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// An 8x8 top-down 32-bit BI_RGB DIB section with every pixel `fill`, in a new memory DC: the
/// DC and its bits' address.
fn dib(ctx: &mut Context, fill: u32) -> (HDC, u32) {
    let mut bi = Vec::new();
    for v in [40u32, W as u32, (-W) as u32] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&32u16.to_le_bytes());
    for v in [0u32; 6] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    let bits = ctx.memory.read::<u32>(BITS_OUT);
    let all: Vec<u8> = (0..W * W).flat_map(|_| fill.to_le_bytes()).collect();
    assert!(crate::guest::write_bytes(&mut ctx.memory, bits, &all));
    (dc, bits)
}

fn px(ctx: &Context, bits: u32, x: i32, y: i32) -> u32 {
    ctx.memory.read::<u32>(bits + ((y * W + x) * 4) as u32)
}

/// Every pixel: `inside(x, y)` ones are `yes`, the rest `no`.
fn check(ctx: &Context, bits: u32, inside: impl Fn(i32, i32) -> bool, yes: u32, no: u32) {
    for y in 0..W {
        for x in 0..W {
            let want = if inside(x, y) { yes } else { no };
            assert_eq!(px(ctx, bits, x, y), want, "pixel {x},{y}");
        }
    }
}

/// The 8x8 clip with a hole at (2, 2)-(4, 4): IntersectClipRect then ExcludeClipRect.
fn hole(ctx: &mut Context, dc: HDC) {
    gdi32::IntersectClipRect(ctx, dc, 0, 0, W, W);
    gdi32::ExcludeClipRect(ctx, dc, 2, 2, 4, 4);
}
fn in_hole(x: i32, y: i32) -> bool {
    (2..4).contains(&x) && (2..4).contains(&y)
}

#[test]
fn patblt_clipped() {
    crate::test_util::in_own_process(concat!(module_path!(), "::patblt_clipped"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let red = gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(0xff, 0, 0));
        // No clip region: the whole rectangle.
        let (dc, bits) = dib(ctx, 0);
        gdi32::SelectObject(ctx, dc, red);
        assert!(gdi32::PatBlt(ctx, dc, 0, 0, W, W, PATCOPY));
        check(ctx, bits, |_, _| true, RED, 0);
        // A hole: everything but the hole (four region rectangles, in three bands).
        let (dc, bits) = dib(ctx, 0);
        gdi32::SelectObject(ctx, dc, red);
        hole(ctx, dc);
        // Negative extents cover x + w + 1 ..= x: columns and rows 1..=W, the last clipped
        // (Wine: dlls/win32u/ntgdi_private.h get_bounding_rect; issue 2076).
        assert!(gdi32::PatBlt(ctx, dc, W, W, -W, -W, PATCOPY));
        check(ctx, bits, |x, y| x >= 1 && y >= 1 && !in_hole(x, y), RED, 0);
        // An empty clip region: nothing.
        let (dc, bits) = dib(ctx, 0);
        gdi32::SelectObject(ctx, dc, red);
        gdi32::IntersectClipRect(ctx, dc, 3, 3, 3, 3);
        assert!(gdi32::PatBlt(ctx, dc, 0, 0, W, W, PATCOPY));
        check(ctx, bits, |_, _| false, RED, 0);
    });
}

#[test]
fn bitblt_clipped() {
    crate::test_util::in_own_process(concat!(module_path!(), "::bitblt_clipped"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let (src, _) = dib(ctx, BLUE);
        // Two disjoint rectangles: columns 3 and 4 excluded.
        let (dc, bits) = dib(ctx, 0);
        gdi32::IntersectClipRect(ctx, dc, 0, 0, W, W);
        gdi32::ExcludeClipRect(ctx, dc, 3, 0, 5, W);
        assert!(gdi32::BitBlt(ctx, dc, 0, 0, W, W, src, 0, 0, SRCCOPY));
        check(ctx, bits, |x, _| !(3..5).contains(&x), BLUE, 0);
        // A 4x4 source stretched to 8x8 under a hole: the pixels left are the unclipped ones.
        let (dc, bits) = dib(ctx, 0);
        hole(ctx, dc);
        assert!(gdi32::StretchBlt(
            ctx, dc, 0, 0, W, W, src, 0, 0, 4, 4, SRCCOPY
        ));
        check(ctx, bits, |x, y| !in_hole(x, y), BLUE, 0);
    });
}

#[test]
fn set_pixel_clipped() {
    crate::test_util::in_own_process(concat!(module_path!(), "::set_pixel_clipped"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let (dc, bits) = dib(ctx, 0);
        hole(ctx, dc);
        let red = COLORREF::from_rgb(0xff, 0, 0);
        // dibdrv_SetPixel: the colour set whether or not the pixel is in the region.
        assert_eq!(gdi32::SetPixel(ctx, dc, 3, 3, red).to_rgb(), [0xff, 0, 0]);
        assert_eq!(gdi32::SetPixel(ctx, dc, 1, 1, red).to_rgb(), [0xff, 0, 0]);
        assert_eq!(gdi32::SetPixel(ctx, dc, 4, 4, red).to_rgb(), [0xff, 0, 0]);
        check(
            ctx,
            bits,
            |x, y| (x, y) == (1, 1) || (x, y) == (4, 4),
            RED,
            0,
        );
    });
}

#[test]
fn line_to_clipped() {
    crate::test_util::in_own_process(concat!(module_path!(), "::line_to_clipped"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // The default pen: black, R2_COPYPEN; a horizontal line from (0, 3) to (8, 3).
        let (dc, bits) = dib(ctx, WHITE);
        hole(ctx, dc);
        assert!(gdi32::MoveToEx(ctx, dc, 0, 3, Ptr::new(0)));
        assert!(gdi32::LineTo(ctx, dc, W, 3));
        check(ctx, bits, |x, y| y == 3 && !in_hole(x, y), 0, WHITE);
        // The position moved to the end point.
        assert!(gdi32::MoveToEx(ctx, dc, 0, 0, Ptr::new(PT_OUT)));
        let p = ctx.memory.read::<POINT>(PT_OUT);
        assert_eq!((p.x, p.y), (W, 3));
        // All clipped away (an empty region): nothing drawn, the position still moves.
        let (dc, bits) = dib(ctx, WHITE);
        gdi32::IntersectClipRect(ctx, dc, 0, 0, 0, 0);
        assert!(gdi32::MoveToEx(ctx, dc, 0, 5, Ptr::new(0)));
        assert!(gdi32::LineTo(ctx, dc, W, 5));
        check(ctx, bits, |_, _| false, 0, WHITE);
        assert!(gdi32::MoveToEx(ctx, dc, 0, 0, Ptr::new(PT_OUT)));
        let p = ctx.memory.read::<POINT>(PT_OUT);
        assert_eq!((p.x, p.y), (W, 5));
    });
}

#[test]
fn ext_text_out_opaque_clipped() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::ext_text_out_opaque_clipped"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            super::font::use_wine_fonts();
            let face: Vec<u8> = "Tahoma\0"
                .encode_utf16()
                .flat_map(u16::to_le_bytes)
                .collect();
            assert!(crate::guest::write_bytes(&mut ctx.memory, FACE, &face));
            let font = gdi32::CreateFontW(ctx, -12, 0, 0, 0, 400, 0, 0, 0, 0, 0, 0, 0, 0, FACE);
            let rect: Vec<u8> = [0i32, 0, W, W]
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            assert!(crate::guest::write_bytes(&mut ctx.memory, RECT_IN, &rect));
            // ETO_OPAQUE with no characters fills the rectangle with the background colour,
            // the hole left alone.
            let (dc, bits) = dib(ctx, 0);
            gdi32::SelectObject(ctx, dc, font);
            gdi32::SetBkColor(ctx, dc, 0x0000ff);
            hole(ctx, dc);
            assert!(gdi32::ExtTextOutW(
                ctx, dc, 0, 0, ETO_OPAQUE, RECT_IN, FACE, 0, 0
            ));
            check(ctx, bits, |x, y| !in_hole(x, y), RED, 0);
        },
    );
}

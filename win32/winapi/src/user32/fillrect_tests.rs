//! FillRect. Expected values from Wine's dlls/user32/tests/uitools.c test_FillRect (a NULL
//! brush (0, not a system color index + 1) fills with the brush the DC already has) and
//! dlls/user32/uitools.c FillRect: a brush handle up to COLOR_MAX + 1 is the system color
//! (index + 1)'s brush; the brush is selected, the rectangle PatBlt'd with PATCOPY, the DC's own
//! brush selected back; 1.

use runtime::Context;

use crate::{Ptr, RECT, gdi32};

const BUF: u32 = 0x3f_0000;
const WHITE: u32 = 0x00ff_ffff;
const COLOR_WINDOW: i32 = 5;
const COLOR_HIGHLIGHT: i32 = 13;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A memory DC with a 4 x 4 top-down 32-bit DIB section selected, every pixel white.
fn white_dib(ctx: &mut Context) -> gdi32::HDC {
    let mut bi = Vec::new();
    for v in [40u32, 4, (-4i32) as u32] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&32u16.to_le_bytes());
    for v in [0u32, 0, 0, 0, 0, 0] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, BUF, &bi));
    let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x800), 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    let bits = ctx.memory.read::<u32>(BUF + 0x800);
    assert_ne!(bits, 0);
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        bits,
        &[0xff; 64]
    ));
    assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), WHITE);
    dc
}

fn rect_at(ctx: &mut Context, at: u32, left: i32, top: i32, right: i32, bottom: i32) -> u32 {
    Ptr::<RECT>::new(at).write(
        &mut ctx.memory,
        RECT {
            left,
            top,
            right,
            bottom,
        },
    );
    at
}

fn stock(ctx: &mut Context, i: gdi32::GetStockObjectArg) -> u32 {
    gdi32::GetStockObject(ctx, Ok(i)).to_raw()
}

#[test]
fn fill_rect_paints_the_brush() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::fill_rect_paints_the_brush"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = white_dib(ctx);
            let black = stock(ctx, gdi32::GetStockObjectArg::BLACK_BRUSH);
            let r = rect_at(ctx, BUF + 0x400, 1, 1, 3, 3);
            assert_eq!(super::FillRect(ctx, dc, Ptr::new(r), black), 1);
            // Inside: black; the right and bottom edges are excluded; outside: white.
            for (x, y) in [(1, 1), (2, 1), (1, 2), (2, 2)] {
                assert_eq!(gdi32::GetPixel(ctx, dc, x, y), 0, "({x},{y})");
            }
            for (x, y) in [(0, 0), (3, 1), (1, 3), (3, 3), (0, 2)] {
                assert_eq!(gdi32::GetPixel(ctx, dc, x, y), WHITE, "({x},{y})");
            }
            // A solid brush of any color.
            let red = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF::from_rgb(0xff, 0, 0)).to_raw();
            let r = rect_at(ctx, BUF + 0x400, 0, 0, 1, 1);
            assert_eq!(super::FillRect(ctx, dc, Ptr::new(r), red), 1);
            assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0x0000_00ff);
        },
    );
}

#[test]
fn fill_rect_system_color_index() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::fill_rect_system_color_index"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = white_dib(ctx);
            // COLOR_HIGHLIGHT + 1 is the highlight color's brush (not white, in any scheme).
            let want = super::GetSysColor(ctx, COLOR_HIGHLIGHT);
            assert_ne!(want, WHITE);
            let r = rect_at(ctx, BUF + 0x400, 0, 0, 2, 2);
            assert_eq!(
                super::FillRect(ctx, dc, Ptr::new(r), (COLOR_HIGHLIGHT + 1) as u32),
                1
            );
            assert_eq!(gdi32::GetPixel(ctx, dc, 1, 1), want);
            assert_eq!(gdi32::GetPixel(ctx, dc, 2, 2), WHITE);
            // COLOR_WINDOW + 1, the usual class background, is the window color.
            let want = super::GetSysColor(ctx, COLOR_WINDOW);
            let r = rect_at(ctx, BUF + 0x400, 0, 0, 1, 1);
            assert_eq!(
                super::FillRect(ctx, dc, Ptr::new(r), (COLOR_WINDOW + 1) as u32),
                1
            );
            assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), want);
        },
    );
}

#[test]
fn fill_rect_null_brush_uses_the_dcs_and_keeps_it() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::fill_rect_null_brush_uses_the_dcs_and_keeps_it"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = white_dib(ctx);
            // uitools.c:58: with the black brush selected, FillRect(hdc, &r, 0) fills black.
            let black = stock(ctx, gdi32::GetStockObjectArg::BLACK_BRUSH);
            gdi32::SelectObject(ctx, dc, gdi32::HGDIOBJ::from_raw(black));
            let r = rect_at(ctx, BUF + 0x400, 0, 0, 5, 5);
            assert_eq!(super::FillRect(ctx, dc, Ptr::new(r), 0), 1);
            assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0);
            assert_eq!(gdi32::GetPixel(ctx, dc, 3, 3), 0);
            // Filling with another brush selects the DC's brush back afterwards.
            let red = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF::from_rgb(0xff, 0, 0));
            let r = rect_at(ctx, BUF + 0x400, 0, 0, 1, 1);
            assert_eq!(super::FillRect(ctx, dc, Ptr::new(r), red.to_raw()), 1);
            assert_eq!(gdi32::GetPixel(ctx, dc, 0, 0), 0x0000_00ff);
            let white = stock(ctx, gdi32::GetStockObjectArg::WHITE_BRUSH);
            let prev = gdi32::SelectObject(ctx, dc, gdi32::HGDIOBJ::from_raw(white));
            assert_eq!(prev.to_raw(), black);
        },
    );
}

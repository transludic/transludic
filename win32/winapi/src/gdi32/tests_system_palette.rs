//! GetSystemPaletteEntries on the true-colour display: Wine's dlls/gdi32/tests/palette.c
//! check_system_palette_entries (lines 203-291): 0 for the screen DC and for an invalid handle,
//! the entries filled from DEFAULT_PALETTE all the same (0-9 its first 10 colours, 246-255 its
//! last 10, black between).
// provenance: wine-data dlls/gdi32/tests/palette.c (ported checks: attribution only)

use runtime::Context;

use crate::gdi32::{self, HDC};

const DEFPAL: u32 = 0x3f_0000;
const ENTRIES: u32 = 0x3f_1000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn fill(ctx: &mut Context, at: u32, n: u32, byte: u8) {
    for i in 0..n {
        ctx.memory.write::<u8>(at + i, byte);
    }
}

/// check_system_palette_entries(hdc).
fn check(ctx: &mut Context, hdc: HDC) {
    fill(ctx, DEFPAL, 80, 0xaa);
    let stock = gdi32::GetStockObject(ctx, Ok(gdi32::GetStockObjectArg::DEFAULT_PALETTE));
    assert_eq!(gdi32::GetPaletteEntries(ctx, stock, 0, 20, DEFPAL), 20);
    let defpal = |ctx: &Context, i: u32| ctx.memory.read::<u32>(DEFPAL + i * 4) & 0x00ff_ffff;
    let entry = |ctx: &Context, i: u32| ctx.memory.read::<u32>(ENTRIES + i * 4);
    // (start, count): the entry i of the output is system entry start + i.
    for (start, count) in [(0u32, 256u32), (0, 10), (10, 246), (246, 10)] {
        fill(ctx, ENTRIES, 1024, 0x55);
        assert_eq!(
            gdi32::GetSystemPaletteEntries(ctx, hdc, start, count, crate::Ptr::new(ENTRIES)),
            0,
            "start {start} count {count}"
        );
        for i in 0..count {
            let sys = start + i;
            let expect = match sys {
                0..=9 => defpal(ctx, sys),
                246..=255 => defpal(ctx, sys - 246 + 10),
                _ => 0,
            };
            assert_eq!(entry(ctx, i), expect, "start {start}, entry {i}");
        }
    }
}

#[test]
fn system_palette_entries_on_a_true_colour_display() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::system_palette_entries_on_a_true_colour_display"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // Wine's test runs it on GetDC(0) when RASTERCAPS has no RC_PALETTE.
            assert_eq!(
                gdi32::GetDeviceCaps(ctx, HDC::null(), Ok(gdi32::GetDeviceCapsArg::RASTERCAPS))
                    & 0x100,
                0
            );
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            check(ctx, hdc);
            check(ctx, HDC::from_raw(0xdead_beef));
            // objects.c: a NULL buffer or a start past 255 writes nothing; a range past 255 stops there.
            assert_eq!(
                gdi32::GetSystemPaletteEntries(ctx, hdc, 0, 256, crate::Ptr::new(0)),
                0
            );
            fill(ctx, ENTRIES, 1024, 0x55);
            assert_eq!(
                gdi32::GetSystemPaletteEntries(ctx, hdc, 256, 4, crate::Ptr::new(ENTRIES)),
                0
            );
            assert_eq!(entry_raw(ctx, 0), 0x5555_5555);
            assert_eq!(
                gdi32::GetSystemPaletteEntries(ctx, hdc, 250, 10, crate::Ptr::new(ENTRIES)),
                0
            );
            assert_eq!(entry_raw(ctx, 6), 0x5555_5555);
        },
    );
}

fn entry_raw(ctx: &Context, i: u32) -> u32 {
    ctx.memory.read::<u32>(ENTRIES + i * 4)
}

/// bitmap.c test_dibsection 598-600 and 719-721 (test_color's GetNearestColor): DIBINDEX past a
/// 1-bit DIB's two entries is pixel 0, colour 0 (Wine: dibdrv/objects.c make_rgb_colorref, then
/// dibdrv_GetNearestColor's pixel_to_colorref). Above 8 bits a DIBINDEX is pixel 0, black.
#[test]
fn nearest_color_of_dibindex_past_the_table() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::nearest_color_of_dibindex_past_the_table"),
        || {
            const BI: u32 = 0x3f_2000;
            const BITS: u32 = 0x3f_3000;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            ctx.memory.write::<[u32; 3]>(BI, [40, 16, 16]);
            ctx.memory.write::<[u16; 2]>(BI + 12, [1, 1]);
            ctx.memory.write::<[u32; 6]>(BI + 16, [0; 6]);
            // Colour 0 red, colour 1 blue (RGBQUAD B, G, R, 0).
            ctx.memory
                .write::<[u8; 8]>(BI + 40, [0, 0, 0xff, 0, 0xff, 0, 0, 0]);
            let dib = gdi32::CreateDIBSection(
                ctx,
                HDC::null(),
                crate::Ptr::new(BI),
                0,
                crate::Ptr::new(BITS),
                0,
                0,
            );
            assert!(!dib.is_null());
            gdi32::SelectObject(ctx, hdc, dib);
            let near =
                |ctx: &mut Context, c: u32| gdi32::GetNearestColor(ctx, hdc, gdi32::COLORREF(c));
            assert_eq!(near(ctx, 0x10ff_0000), 0x0000ff);
            assert_eq!(near(ctx, 0x10ff_0001), 0xff0000);
            assert_eq!(near(ctx, 0x10ff_0002), 0x0000ff);
            // SetPixel answers the same colours (bitmap.c 598-600 test_color: c0, c1, c0).
            for (c, want) in [
                (0x10ff_0000, 0x0000ff),
                (0x10ff_0001, 0xff0000),
                (0x10ff_0002, 0x0000ff),
            ] {
                assert_eq!(
                    gdi32::SetPixel(ctx, hdc, 0, 0, gdi32::COLORREF(c)).0,
                    want,
                    "{c:x}"
                );
            }
            // A 32-bit DIB: DIBINDEX is pixel 0.
            ctx.memory.write::<[u16; 2]>(BI + 12, [1, 32]);
            let dib32 = gdi32::CreateDIBSection(
                ctx,
                HDC::null(),
                crate::Ptr::new(BI),
                0,
                crate::Ptr::new(BITS),
                0,
                0,
            );
            gdi32::SelectObject(ctx, hdc, dib32);
            assert_eq!(near(ctx, 0x10ff_0002), 0);
        },
    );
}

/// SetPixel on a display DC (GetDC(NULL): a 1x1 mono placeholder here, the 32-bit screen in
/// Windows and Wine) answers the colour asked for, not the placeholder's black or white
/// (review of gdipal round 2; main's and Wine's answer on a 32-bpp screen).
#[test]
fn set_pixel_on_a_display_dc_answers_the_colour() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::set_pixel_on_a_display_dc_answers_the_colour"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = crate::user32::GetDC(ctx, crate::user32::HWND::null());
            for c in [0x0000ff, 0x00ff00] {
                assert_eq!(
                    gdi32::SetPixel(ctx, hdc, 0, 0, gdi32::COLORREF(c)).0,
                    c,
                    "{c:06x}"
                );
            }
        },
    );
}

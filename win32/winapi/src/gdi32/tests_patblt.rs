//! A DC's brush (SelectObject, GetCurrentObject) and PatBlt filling with it at every DIB depth.
//! Expected values are Wine's: dlls/gdi32/tests/gdiobj.c (GetCurrentObject(OBJ_BRUSH) is the
//! selected brush), dlls/win32u/dc.c set_initial_dc_state (WHITE_BRUSH), and the pixels Wine's
//! dibdrv writes: dibdrv/graphics.c dibdrv_PatBlt (get_rop2_from_rop; BLACK/WHITE/NOT/NOP
//! without the brush), dibdrv/objects.c get_pixel_color and calc_and_xor_masks, and
//! dibdrv/primitives.c colorref_to_pixel_* and solid_rects_* worked by hand for each case.

use runtime::Context;

use crate::gdi32::{self, COLORREF, GetStockObjectArg, HDC, HGDIOBJ};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const PATCOPY: u32 = 0x00f0_0021;
const PATINVERT: u32 = 0x005a_0049;
const DSTINVERT: u32 = 0x0055_0009;
const BLACKNESS: u32 = 0x0000_0042;
const WHITENESS: u32 = 0x00ff_0062;
const SRCCOPY: u32 = 0x00cc_0020;
const OBJ_BRUSH: u32 = 2;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A top-down `bpp`-bit BI_RGB DIB section, w x h, with colour table `table` (RGB colours),
/// selected into a new memory DC: the DC and its bits' address.
fn dib(ctx: &mut Context, w: i32, h: i32, bpp: u16, table: &[u32]) -> (HDC, u32) {
    let mut bi = Vec::new();
    for v in [40u32, w as u32, (-h) as u32] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&bpp.to_le_bytes());
    for v in [0u32, 0, 0, 0, table.len() as u32, 0] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    for &c in table {
        // RGBQUAD: blue, green, red, reserved.
        bi.extend_from_slice(&[(c >> 16) as u8, (c >> 8) as u8, c as u8, 0]);
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let bmp = gdi32::CreateDIBSection(
        ctx,
        dc,
        crate::Ptr::new(BI),
        0,
        crate::Ptr::new(BITS_OUT),
        0,
        0,
    );
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    (dc, ctx.memory.read::<u32>(BITS_OUT))
}

fn solid(ctx: &mut Context, r: u8, g: u8, b: u8) -> HGDIOBJ {
    gdi32::CreateSolidBrush(ctx, COLORREF::from_rgb(r, g, b))
}

fn stock(ctx: &mut Context, i: GetStockObjectArg) -> HGDIOBJ {
    gdi32::GetStockObject(ctx, Ok(i))
}

#[test]
fn brush_selection() {
    crate::test_util::in_own_process(concat!(module_path!(), "::brush_selection"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let white = stock(ctx, GetStockObjectArg::WHITE_BRUSH);
        // set_initial_dc_state: a new DC has the stock WHITE_BRUSH.
        assert_eq!(gdi32::GetCurrentObject(ctx, dc, OBJ_BRUSH), white);
        let red = solid(ctx, 0xff, 0, 0);
        assert_eq!(gdi32::SelectObject(ctx, dc, red), white);
        // gdiobj.c:232: GetCurrentObject(OBJ_BRUSH) is the selected brush.
        assert_eq!(gdi32::GetCurrentObject(ctx, dc, OBJ_BRUSH), red);
        let blue = solid(ctx, 0, 0, 0xff);
        assert_eq!(gdi32::SelectObject(ctx, dc, blue), red);
        assert_eq!(gdi32::SelectObject(ctx, dc, white), blue);
        assert_eq!(gdi32::GetCurrentObject(ctx, dc, OBJ_BRUSH), white);
    });
}

#[test]
fn pat_blt_32() {
    crate::test_util::in_own_process(concat!(module_path!(), "::pat_blt_32"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let (dc, bits) = dib(ctx, 4, 2, 32, &[]);
        // A new DC's WHITE_BRUSH: colorref_to_pixel_888 0x00ffffff.
        assert!(gdi32::PatBlt(ctx, dc, 0, 0, 1, 1, PATCOPY));
        assert_eq!(ctx.memory.read::<u32>(bits), 0x00ff_ffff);
        let red = solid(ctx, 0xff, 0, 0);
        gdi32::SelectObject(ctx, dc, red);
        assert!(gdi32::PatBlt(ctx, dc, 0, 0, 2, 1, PATCOPY));
        assert_eq!(
            ctx.memory.read::<[u32; 4]>(bits),
            [0x00ff_0000, 0x00ff_0000, 0, 0]
        );
        // R2_XORPEN (and ~0, xor the pixel) over both rows. A negative width covers
        // x + w + 1 ..= x: columns 1 and 2 (Wine: dlls/win32u/ntgdi_private.h
        // get_bounding_rect, left = 2 - 2 + 1, right = 2 + 1; issue 2076).
        assert!(gdi32::PatBlt(ctx, dc, 2, 0, -2, 2, PATINVERT));
        assert_eq!(
            ctx.memory.read::<[u32; 4]>(bits),
            [0x00ff_0000, 0, 0x00ff_0000, 0]
        );
        assert_eq!(
            ctx.memory.read::<[u32; 4]>(bits + 16),
            [0, 0x00ff_0000, 0x00ff_0000, 0]
        );
        // DSTINVERT ignores the brush; the whole dword is inverted.
        assert!(gdi32::PatBlt(ctx, dc, 3, 1, 1, 1, DSTINVERT));
        assert_eq!(ctx.memory.read::<u32>(bits + 28), 0xffff_ffff);
        // Clipped to the bitmap.
        assert!(gdi32::PatBlt(ctx, dc, 3, -5, 10, 6, BLACKNESS));
        assert_eq!(ctx.memory.read::<u32>(bits + 12), 0);
        assert_eq!(ctx.memory.read::<u32>(bits + 28), 0xffff_ffff);
        // A rop that reads the source, or an unknown DC: FALSE (NtGdiPatBlt).
        assert!(!gdi32::PatBlt(ctx, dc, 0, 0, 1, 1, SRCCOPY));
        assert!(!gdi32::PatBlt(
            ctx,
            HDC::from_raw(0xdead_beef),
            0,
            0,
            1,
            1,
            PATCOPY
        ));
    });
}

/// Issue 2076: a mirrored mapping (as under LAYOUT_RTL) makes the device extent negative.
/// MM_ANISOTROPIC, window extent 1, viewport extent -1 from 3: x maps to 3 - x, so
/// PatBlt(0, 0, 4, 1) has device x 3 and width -4, whose bounding rectangle is columns 0..=3
/// (Wine: dlls/win32u/bitblt.c get_vis_rectangles, ntgdi_private.h get_bounding_rect: left
/// -1 + 1, right 3 + 1). The y axis mirrored too: rows 0..=1 from device y 1, height -2.
#[test]
fn negative_device_extent_covers_its_first_column() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::negative_device_extent_covers_its_first_column"
        ),
        || {
            const MM_ANISOTROPIC: i32 = 8;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (dc, bits) = dib(ctx, 4, 3, 32, &[]);
            gdi32::SetMapMode(ctx, dc, MM_ANISOTROPIC);
            assert!(gdi32::SetWindowExtEx(ctx, dc, 1, 1, 0));
            assert!(gdi32::SetViewportExtEx(ctx, dc, -1, -1, 0));
            assert!(gdi32::SetViewportOrgEx(ctx, dc, 3, 1, 0));
            assert!(gdi32::PatBlt(ctx, dc, 0, 0, 4, 2, WHITENESS));
            assert_eq!(ctx.memory.read::<[u32; 4]>(bits), [0xffff_ffff; 4]);
            assert_eq!(ctx.memory.read::<[u32; 4]>(bits + 16), [0xffff_ffff; 4]);
            assert_eq!(ctx.memory.read::<[u32; 4]>(bits + 32), [0; 4]);
        },
    );
}

#[test]
fn null_and_hatched_brushes() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::null_and_hatched_brushes"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (dc, bits) = dib(ctx, 2, 1, 32, &[]);
            let null = stock(ctx, GetStockObjectArg::NULL_BRUSH);
            gdi32::SelectObject(ctx, dc, null);
            // Wine's null_brush draws nothing (issue 1425's gdi32 half)...
            assert!(gdi32::PatBlt(ctx, dc, 0, 0, 2, 1, PATCOPY));
            assert_eq!(ctx.memory.read::<[u32; 2]>(bits), [0, 0]);
            // ...but WHITENESS doesn't use the brush.
            assert!(gdi32::PatBlt(ctx, dc, 0, 0, 1, 1, WHITENESS));
            assert_eq!(ctx.memory.read::<[u32; 2]>(bits), [0xffff_ffff, 0]);
            // Row 0 of a horizontal hatch has no line: the background colour, white (hatch.rs).
            let hatch = gdi32::CreateHatchBrush(ctx, 0, COLORREF::from_rgb(1, 2, 3));
            gdi32::SelectObject(ctx, dc, hatch);
            assert!(gdi32::PatBlt(ctx, dc, 1, 0, 1, 1, PATCOPY));
            assert_eq!(ctx.memory.read::<[u32; 2]>(bits), [0xffff_ffff, 0xff_ffff]);
        },
    );
}

#[test]
fn pat_blt_16_24() {
    crate::test_util::in_own_process(concat!(module_path!(), "::pat_blt_16_24"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // colorref_to_pixel_555: (0xff >> 3) << 10 | (0x80 >> 3) << 5 | 0x08 >> 3 = 0x7e01.
        let (dc, bits) = dib(ctx, 4, 1, 16, &[]);
        let b = solid(ctx, 0xff, 0x80, 0x08);
        gdi32::SelectObject(ctx, dc, b);
        assert!(gdi32::PatBlt(ctx, dc, 1, 0, 2, 1, PATCOPY));
        assert_eq!(ctx.memory.read::<[u16; 4]>(bits), [0, 0x7e01, 0x7e01, 0]);
        // colorref_to_pixel_888 at 24 bits: B, G, R bytes.
        let (dc, bits) = dib(ctx, 2, 1, 24, &[]);
        let b = solid(ctx, 1, 2, 3);
        gdi32::SelectObject(ctx, dc, b);
        assert!(gdi32::PatBlt(ctx, dc, 1, 0, 1, 1, PATCOPY));
        assert_eq!(ctx.memory.read::<[u8; 6]>(bits), [0, 0, 0, 3, 2, 1]);
    });
}

#[test]
fn pat_blt_palettized() {
    crate::test_util::in_own_process(concat!(module_path!(), "::pat_blt_palettized"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // rgb_to_pixel_colortable: the nearest entry, (250, 0, 0) -> 1. The entries are
        // COLORREFs (0x00bbggrr): dib() writes byte 16 as the RGBQUAD's blue.
        let table = [0x000000, 0x0000ff, 0x00ff00, 0xff0000];
        let (dc, bits) = dib(ctx, 4, 1, 8, &table);
        let b = solid(ctx, 250, 0, 0);
        gdi32::SelectObject(ctx, dc, b);
        assert!(gdi32::PatBlt(ctx, dc, 0, 0, 2, 1, PATCOPY));
        // WHITENESS is xor ~0 on the index (dibdrv_PatBlt's shortcut): 0xff, not "white".
        assert!(gdi32::PatBlt(ctx, dc, 3, 0, 1, 1, WHITENESS));
        assert_eq!(ctx.memory.read::<[u8; 4]>(bits), [1, 1, 0, 0xff]);
        // 4 bits: pixel 1 is the low nibble.
        let (dc, bits) = dib(ctx, 4, 1, 4, &[0x000000, 0xffffff]);
        let w = stock(ctx, GetStockObjectArg::WHITE_BRUSH);
        gdi32::SelectObject(ctx, dc, w);
        assert!(gdi32::PatBlt(ctx, dc, 1, 0, 1, 1, PATCOPY));
        assert_eq!(ctx.memory.read::<[u8; 2]>(bits), [0x01, 0]);
        // 1 bit (get_pixel_color's mono fixup): an exact table colour is its entry; another is
        // the entry the background colour (white, entry 1) isn't: 0.
        let (dc, bits) = dib(ctx, 8, 1, 1, &[0x000000, 0xffffff]);
        gdi32::SelectObject(ctx, dc, w);
        assert!(gdi32::PatBlt(ctx, dc, 0, 0, 3, 1, PATCOPY));
        assert_eq!(ctx.memory.read::<u8>(bits), 0xe0);
        let reddish = solid(ctx, 200, 0, 0);
        gdi32::SelectObject(ctx, dc, reddish);
        assert!(gdi32::PatBlt(ctx, dc, 1, 0, 1, 1, PATCOPY));
        assert_eq!(ctx.memory.read::<u8>(bits), 0xa0);
    });
}

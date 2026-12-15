//! Drawing on a DC whose bitmap has no pixels: a screen DC (CreateDC("DISPLAY")) and a new
//! memory DC's 1x1 default bitmap. Each draw path (blits both ways, SetDIBitsToDevice,
//! StretchDIBits, ExtTextOut's opaque fill and text, LineTo, Get/SetBitmapBits) must leave guest
//! memory from address 0 alone: those bitmaps' pixel address is 0 here, and an unguarded path
//! wrote the program's low memory (the review of gdimf2's SetPixel fix). The calls' answers are
//! Wine's (dlls/win32u/bitblt.c NtGdiBitBlt/NtGdiStretchBlt TRUE, dib.c
//! NtGdiSetDIBitsToDeviceInternal the line count, NtGdiStretchDIBitsInternal the line count,
//! painting.c NtGdiLineTo TRUE), not our output.

use runtime::Context;

use crate::{Ptr, gdi32, gdi32::HDC};

const BI: u32 = 0x3f_0000;
const BITS: u32 = 0x3f_1000;
const BITS_OUT: u32 = 0x3f_2000;
const STR: u32 = 0x3f_3000;
const RECT: u32 = 0x3f_3100;
const SRCCOPY: u32 = 0x00cc_0020;
const ETO_OPAQUE: u32 = 2;
/// The low guest memory each test fills and checks.
const LOW: usize = 0x4000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A screen DC, with guest memory 0..LOW filled with 0xa5.
fn screen(ctx: &mut Context) -> HDC {
    crate::guest::write_bytes(&mut ctx.memory, STR, b"DISPLAY\0");
    let dc = gdi32::CreateDCA(ctx, STR, 0, 0, 0);
    assert!(!dc.is_null());
    crate::guest::write_bytes(&mut ctx.memory, 0, &[0xa5; LOW]);
    dc
}

/// A memory DC holding a 32-bit top-down w x h bitmap without pixels, so the blit, DIB and
/// line paths get past their format checks to the pixel guard.
fn pixelless(ctx: &mut Context, w: u32, h: u32) -> HDC {
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let bare = crate::bitmap_format::Bitmap::new_simple(w, h, 0);
    let (bmp, _) = gdi32::lock().new_bitmap_handle(bare);
    assert!(!gdi32::SelectObject(ctx, dc, bmp).is_null());
    crate::guest::write_bytes(&mut ctx.memory, 0, &[0xa5; LOW]);
    dc
}

/// Whether the faked! site starting `what` was hit.
fn faked_hit(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|&(_, _, w, n)| w.starts_with(what) && n > 0)
}

fn low_untouched(ctx: &Context) {
    assert_eq!(
        crate::guest::bytes(&ctx.memory, 0, LOW),
        Some(&[0xa5; LOW][..])
    );
}

/// A top-down 8x8 32-bit BI_RGB BITMAPINFOHEADER at BI, its bits (0x77) at BITS.
fn header(ctx: &mut Context) {
    ctx.memory.write::<[u32; 3]>(BI, [40, 8, (-8i32) as u32]);
    ctx.memory.write::<[u16; 2]>(BI + 12, [1, 32]);
    ctx.memory.write::<[u32; 6]>(BI + 16, [0; 6]);
    crate::guest::write_bytes(&mut ctx.memory, BITS, &[0x77; 8 * 8 * 4]);
}

/// A memory DC with an 8x8 32-bit DIB section selected.
fn dib_dc(ctx: &mut Context) -> HDC {
    header(ctx);
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    let bmp = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
    assert!(!bmp.is_null());
    gdi32::SelectObject(ctx, dc, bmp);
    dc
}

#[test]
fn blits_on_a_screen_dc() {
    crate::test_util::in_own_process(concat!(module_path!(), "::blits_on_a_screen_dc"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let mem_dc = dib_dc(ctx);
        let scr = screen(ctx);
        assert!(gdi32::BitBlt(ctx, scr, 0, 0, 8, 8, mem_dc, 0, 0, SRCCOPY));
        assert!(gdi32::BitBlt(ctx, mem_dc, 0, 0, 8, 8, scr, 0, 0, SRCCOPY));
        assert!(gdi32::StretchBlt(
            ctx, scr, 0, 0, 16, 16, mem_dc, 0, 0, 8, 8, SRCCOPY
        ));
        low_untouched(ctx);
        let bare = pixelless(ctx, 16, 16);
        assert!(gdi32::BitBlt(ctx, bare, 0, 0, 8, 8, mem_dc, 0, 0, SRCCOPY));
        assert!(faked_hit("blit into a bitmap without pixels"));
        assert!(gdi32::BitBlt(ctx, mem_dc, 0, 0, 8, 8, bare, 0, 0, SRCCOPY));
        assert!(faked_hit("blit from a bitmap without pixels"));
        low_untouched(ctx);
    });
}

#[test]
fn dib_to_device_on_a_screen_dc() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::dib_to_device_on_a_screen_dc"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            header(ctx);
            let scr = screen(ctx);
            let n = gdi32::SetDIBitsToDevice(
                ctx,
                scr,
                0,
                0,
                8,
                8,
                0,
                0,
                0,
                8,
                Ptr::new(BITS),
                Ptr::new(BI),
                0,
            );
            assert_eq!(n, 8);
            let n = gdi32::StretchDIBits(ctx, scr, 0, 0, 8, 8, 0, 0, 8, 8, BITS, BI, 0, SRCCOPY);
            assert_eq!(n, 8);
            low_untouched(ctx);
            let bare = pixelless(ctx, 16, 16);
            let n = gdi32::SetDIBitsToDevice(
                ctx,
                bare,
                0,
                0,
                8,
                8,
                0,
                0,
                0,
                8,
                Ptr::new(BITS),
                Ptr::new(BI),
                0,
            );
            assert_eq!(n, 8);
            assert!(faked_hit("SetDIBitsToDevice into a bitmap without pixels"));
            let n = gdi32::StretchDIBits(ctx, bare, 0, 0, 8, 8, 0, 0, 8, 8, BITS, BI, 0, SRCCOPY);
            assert_eq!(n, 8);
            assert!(faked_hit("blit into a bitmap without pixels"));
            low_untouched(ctx);
        },
    );
}

#[test]
fn text_and_lines_on_a_screen_dc() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::text_and_lines_on_a_screen_dc"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let scr = screen(ctx);
            crate::guest::write_bytes(&mut ctx.memory, STR, b"Ab\0");
            ctx.memory.write::<[i32; 4]>(RECT, [0, 0, 32, 16]);
            gdi32::ExtTextOutA(ctx, scr, 0, 0, ETO_OPAQUE, RECT, STR, 2, 0);
            gdi32::TextOutA(ctx, scr, 2, 2, STR, 2);
            assert!(gdi32::MoveToEx(ctx, scr, 0, 0, Ptr::new(0)));
            assert!(gdi32::LineTo(ctx, scr, 16, 4));
            assert!(faked_hit("text or fill drawn into a bitmap without pixels"));
            low_untouched(ctx);
            let bare = pixelless(ctx, 16, 16);
            assert!(gdi32::MoveToEx(ctx, bare, 0, 0, Ptr::new(0)));
            assert!(gdi32::LineTo(ctx, bare, 15, 3));
            assert!(faked_hit("LineTo into a bitmap without pixels"));
            low_untouched(ctx);
        },
    );
}

#[test]
fn bitmap_bits_of_the_default_bitmap() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::bitmap_bits_of_the_default_bitmap"),
        || {
            const OBJ_BITMAP: u32 = 7;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let bmp = gdi32::GetCurrentObject(ctx, dc, OBJ_BITMAP);
            assert!(!bmp.is_null());
            crate::guest::write_bytes(&mut ctx.memory, 0, &[0xa5; LOW]);
            crate::guest::write_bytes(&mut ctx.memory, BITS, &[0xff; 4]);
            gdi32::SetBitmapBits(ctx, bmp, 4, BITS);
            gdi32::GetBitmapBits(ctx, bmp, 4, BITS_OUT);
            assert!(faked_hit(
                "GetBitmapBits/SetBitmapBits of a bitmap without pixels"
            ));
            low_untouched(ctx);
        },
    );
}

/// Brush fills (PatBlt, FillRect, and BitBlt with a rop that doesn't read the source, which is
/// a PatBlt) on a screen DC and on a pixel-less 32-bit bitmap: TRUE (Wine: NtGdiPatBlt,
/// NtGdiBitBlt) and FillRect 1 (user32 FillRect), nothing written from address 0.
#[test]
fn fills_on_a_screen_dc() {
    crate::test_util::in_own_process(concat!(module_path!(), "::fills_on_a_screen_dc"), || {
        const PATCOPY: u32 = 0x00f0_0021;
        const BLACKNESS: u32 = 0x0000_0042;
        let mut ctx = setup();
        let ctx = &mut ctx;
        let brush = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF::from_rgb(0x12, 0x34, 0x56));
        ctx.memory.write::<[i32; 4]>(RECT, [0, 0, 8, 8]);
        for dc in [screen(ctx), pixelless(ctx, 16, 16)] {
            gdi32::SelectObject(ctx, dc, brush);
            assert!(gdi32::PatBlt(ctx, dc, 0, 0, 8, 8, PATCOPY));
            assert_eq!(
                crate::user32::FillRect(ctx, dc, Ptr::new(RECT), brush.to_raw()),
                1
            );
            assert!(gdi32::BitBlt(
                ctx,
                dc,
                0,
                0,
                8,
                8,
                HDC::null(),
                0,
                0,
                BLACKNESS
            ));
            assert!(gdi32::BitBlt(
                ctx,
                dc,
                0,
                0,
                8,
                8,
                HDC::null(),
                0,
                0,
                PATCOPY
            ));
            low_untouched(ctx);
        }
        assert!(faked_hit("brush fill into a bitmap without pixels"));
    });
}

/// TransparentBlt and AlphaBlend from or into a pixel-less bitmap: FALSE, nothing read or
/// written from address 0 (Windows reads the screen; here there is none).
#[test]
fn msimg32_on_a_pixelless_bitmap() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::msimg32_on_a_pixelless_bitmap"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let mem_dc = dib_dc(ctx);
            let bare = pixelless(ctx, 8, 8);
            let blend = 0x00ff_0000; // AC_SRC_OVER, constant alpha 255
            for (dst, src) in [(mem_dc, bare), (bare, mem_dc)] {
                assert!(!crate::msimg32::TransparentBlt(
                    ctx, dst, 0, 0, 8, 8, src, 0, 0, 8, 8, 0
                ));
                assert!(!crate::msimg32::AlphaBlend(
                    ctx, dst, 0, 0, 8, 8, src, 0, 0, 8, 8, blend
                ));
                low_untouched(ctx);
            }
            assert!(faked_hit(
                "TransparentBlt from or into a bitmap without pixels"
            ));
            assert!(faked_hit("AlphaBlend from or into a bitmap without pixels"));
        },
    );
}

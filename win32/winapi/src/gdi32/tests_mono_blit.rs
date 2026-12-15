//! BitBlt into a 1-bit device bitmap: from a 1-bit DDB the bits as they are, whatever the
//! colours; from a 1-bit DIB section white where the source pixel is the source DC's background
//! colour's, black elsewhere; from a 32-bit DIB the same by exact colour. Ported from Wine's
//! dlls/gdi32/tests/bitmap.c test_bitmap_colors (1658-1718: the "mono DDB bitmap" and "mono DIB
//! section" blocks) for fg 000000 bg ffffff; the 32-bit case worked by hand from dlls/win32u/
//! dibdrv/primitives.c convert_to_1 (rgb_to_pixel_mono with a one-entry background table).

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, HDC},
};

const PATTERN: u32 = 0x3f_0000;
const BUF: u32 = 0x3f_1000;
const BI: u32 = 0x3f_2000;
const BITS_PTR: u32 = 0x3f_3000;
const SRCCOPY: u32 = 0x00cc_0020;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// The first 16-bit word of the bitmap selected into `hdc` (GetBitmapBits).
fn first_word(ctx: &mut Context, hdc: HDC) -> u16 {
    const OBJ_BITMAP: u32 = 7;
    let hbm = gdi32::GetCurrentObject(ctx, hdc, OBJ_BITMAP);
    assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 32, BUF), 32);
    ctx.memory.read::<u16>(BUF)
}

/// A 16 x 16 top-down DIB section of `bpp` bits with colour table `colors` (B, G, R, 0 each).
fn dib_section(ctx: &mut Context, bpp: u16, colors: &[[u8; 4]]) -> (gdi32::HGDIOBJ, u32) {
    let mut bi = Vec::new();
    for v in [40u32, 16, (-16i32) as u32] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&bpp.to_le_bytes());
    bi.extend_from_slice(&[0; 24]);
    for c in colors {
        bi.extend_from_slice(c);
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
    let h = gdi32::CreateDIBSection(ctx, HDC::null(), Ptr::new(BI), 0, Ptr::new(BITS_PTR), 0, 0);
    assert!(!h.is_null());
    (h, ctx.memory.read::<u32>(BITS_PTR))
}

#[test]
fn blit_into_mono_ddb() {
    crate::test_util::in_own_process(concat!(module_path!(), "::blit_into_mono_ddb"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let hbmp = gdi32::CreateBitmap(ctx, 16, 16, 1, 1, 0);
        gdi32::SelectObject(ctx, hdc, hbmp);
        gdi32::SetTextColor(ctx, hdc, 0);
        gdi32::SetBkColor(ctx, hdc, 0x00ff_ffff);

        // mono DDB bitmap: 0x5555 both times, the source DC's colours notwithstanding.
        let words: Vec<u8> = [0x5555u16; 8]
            .iter()
            .flat_map(|w| w.to_le_bytes())
            .collect();
        assert!(crate::guest::write_bytes(&mut ctx.memory, PATTERN, &words));
        let bitmap = gdi32::CreateBitmap(ctx, 16, 8, 1, 1, PATTERN);
        let memdc = gdi32::CreateCompatibleDC(ctx, hdc);
        gdi32::SelectObject(ctx, memdc, bitmap);
        assert!(gdi32::BitBlt(ctx, hdc, 0, 0, 16, 8, memdc, 0, 0, SRCCOPY));
        assert_eq!(first_word(ctx, hdc), 0x5555);
        gdi32::SetTextColor(ctx, memdc, 0x00ff_ffff);
        gdi32::SetBkColor(ctx, memdc, 0);
        assert!(gdi32::BitBlt(ctx, hdc, 0, 0, 16, 8, memdc, 0, 0, SRCCOPY));
        assert_eq!(first_word(ctx, hdc), 0x5555);

        // mono DIB section, table (ff,ff,f0), (20,0,0); the source background black.
        let (dib, bits) = dib_section(ctx, 1, &[[0xf0, 0xff, 0xff, 0], [0, 0, 0x20, 0]]);
        crate::guest::fill(&mut ctx.memory, bits, 64, 0x55);
        let prev = gdi32::SelectObject(ctx, memdc, dib);
        gdi32::DeleteObject(ctx, prev);
        assert!(gdi32::BitBlt(ctx, hdc, 0, 0, 16, 8, memdc, 0, 0, SRCCOPY));
        assert_eq!(first_word(ctx, hdc), 0x5555);

        // Table (0,0,10), (ff,f0,ff).
        let (dib, bits) = dib_section(ctx, 1, &[[0x10, 0, 0, 0], [0xff, 0xf0, 0xff, 0]]);
        crate::guest::fill(&mut ctx.memory, bits, 64, 0x55);
        let prev = gdi32::SelectObject(ctx, memdc, dib);
        gdi32::DeleteObject(ctx, prev);
        assert!(gdi32::BitBlt(ctx, hdc, 0, 0, 16, 8, memdc, 0, 0, SRCCOPY));
        assert_eq!(first_word(ctx, hdc), 0xaaaa);

        gdi32::SetTextColor(ctx, memdc, 0x0000_1400);
        gdi32::SetBkColor(ctx, memdc, 0x00f0_f0f0);
        assert!(gdi32::BitBlt(ctx, hdc, 0, 0, 16, 8, memdc, 0, 0, SRCCOPY));
        assert_eq!(first_word(ctx, hdc), 0x5555);

        gdi32::SetTextColor(ctx, memdc, 0x00fa_fafa);
        gdi32::SetBkColor(ctx, memdc, 0x000a_0a0a);
        assert!(gdi32::BitBlt(ctx, hdc, 0, 0, 16, 8, memdc, 0, 0, SRCCOPY));
        assert_eq!(first_word(ctx, hdc), 0xaaaa);

        // A 32-bit source: white exactly where the pixel is the source's background colour
        // (a mask, as TransparentBlt-style code makes one), black elsewhere.
        let (dib, bits) = dib_section(ctx, 32, &[]);
        for x in 0..16u32 {
            let px: u32 = if x % 2 == 1 { 0x00ff_00ff } else { 0x00fe_00ff };
            ctx.memory.write::<u32>(bits + 4 * x, px);
        }
        let prev = gdi32::SelectObject(ctx, memdc, dib);
        gdi32::DeleteObject(ctx, prev);
        gdi32::SetBkColor(ctx, memdc, 0x00ff_00ff); // magenta, as COLORREF and as B,G,R,X
        assert!(gdi32::BitBlt(ctx, hdc, 0, 0, 16, 1, memdc, 0, 0, SRCCOPY));
        assert_eq!(first_word(ctx, hdc), 0x5555);
    });
}

/// A new memory DC's 1x1 default bitmap has no pixels here: a blit into it writes nothing
/// (issue 1857), and answers TRUE.
#[test]
fn blit_into_default_mono_bitmap() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::blit_into_default_mono_bitmap"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let src = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let (dib, _) = dib_section(ctx, 32, &[]);
            gdi32::SelectObject(ctx, src, dib);
            // (After the section: its bits may be low in this small address space.)
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                0,
                &[0x5a; 0x4000]
            ));
            assert!(gdi32::BitBlt(ctx, hdc, 0, 0, 1, 1, src, 0, 0, SRCCOPY));
            let low = crate::guest::bytes(&ctx.memory, 0, 0x4000).unwrap();
            assert!(low.iter().all(|&b| b == 0x5a));
        },
    );
}

/// A solid pen on a 1-bit DDB: test_bitmap_colors' "solid pen" block (bitmap.c 1636-1646):
/// black unless the colour is exactly white or the background colour (is_black_pen), for
/// fg 000000 bg ffffff and for fg ffffff bg 000000.
#[test]
fn pen_on_mono_ddb() {
    crate::test_util::in_own_process(concat!(module_path!(), "::pen_on_mono_ddb"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let hbmp = gdi32::CreateBitmap(ctx, 16, 16, 1, 1, 0);
        gdi32::SelectObject(ctx, hdc, hbmp);
        let is_black_pen = |fg: u32, bg: u32, c: u32| {
            if fg == 0 || bg == 0x00ff_ffff {
                c != 0x00ff_ffff && c != bg
            } else {
                c == 0 || c == bg
            }
        };
        for (fg, bg) in [(0, 0x00ff_ffff), (0x00ff_ffff, 0)] {
            gdi32::SetTextColor(ctx, hdc, fg);
            gdi32::SetBkColor(ctx, hdc, bg);
            for c in [0, 0x00ff_ffff, 0x00ff_8700, 0x0080_8080, 0x00fe_ffff] {
                // The opposite of what the pen should leave, first.
                let other = if is_black_pen(fg, bg, c) { 0xffff } else { 0 };
                let words: Vec<u8> = [other as u16; 16]
                    .iter()
                    .flat_map(|w| w.to_le_bytes())
                    .collect();
                assert!(crate::guest::write_bytes(&mut ctx.memory, PATTERN, &words));
                assert_eq!(gdi32::SetBitmapBits(ctx, hbmp, 32, PATTERN), 32);
                let pen = gdi32::CreatePen(ctx, 0, 1, gdi32::COLORREF(c));
                let old = gdi32::SelectObject(ctx, hdc, pen);
                gdi32::MoveToEx(ctx, hdc, 0, 0, Ptr::new(0));
                assert!(gdi32::LineTo(ctx, hdc, 16, 0));
                let want: u16 = if is_black_pen(fg, bg, c) { 0 } else { 0xffff };
                assert_eq!(
                    first_word(ctx, hdc),
                    want,
                    "pen {c:06x} fg {fg:06x} bg {bg:06x}"
                );
                let prev = gdi32::SelectObject(ctx, hdc, old);
                gdi32::DeleteObject(ctx, prev);
            }
        }
    });
}

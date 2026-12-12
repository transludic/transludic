//! CreateBitmap keeps the depth asked for, GetBitmapBits / SetBitmapBits move 2-byte aligned
//! top-down rows, and a 1-bit bitmap blits in the destination DC's colours (issue 1483).
//! Expected values: Wine's dlls/gdi32/tests/bitmap.c test_bitmap (1535-1593, ported), and
//! dlls/win32u/bitmap.c NtGdiCreateBitmap / NtGdiGetBitmapBits / NtGdiSetBitmapBits and
//! bitblt.c get_mono_dc_colors worked by hand.

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, HBITMAP, HDC},
};

const BITS_IN: u32 = 0x3f_0000;
const BM: u32 = 0x3f_1000;
const BUF: u32 = 0x3f_2000;
const BI: u32 = 0x3f_3000;
const BITS_OUT: u32 = 0x3f_3100;
const SRCCOPY: u32 = 0x00cc_0020;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn buf(ctx: &Context, n: u32) -> Vec<u8> {
    crate::guest::bytes(&ctx.memory, BUF, n as usize)
        .unwrap()
        .to_vec()
}

#[test]
fn mono_bitmap_as_bitmap_c() {
    crate::test_util::in_own_process(concat!(module_path!(), "::mono_bitmap_as_bitmap_c"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // bitmap.c:1534: CreateBitmap(15, 15, 1, 1, NULL).
        let hbm = gdi32::CreateBitmap(ctx, 15, 15, 1, 1, 0);
        assert!(!hbm.is_null());
        let n = gdi32::GetObjectW(ctx, hbm.into(), 24, BM);
        assert_eq!(n, 24, "1538");
        let words: Vec<u32> = (0..6).map(|i| ctx.memory.read::<u32>(BM + 4 * i)).collect();
        // bmType 0, 15 x 15, bmWidthBytes 2, 1 plane, 1 bit, bmBits NULL (1540-1546).
        assert_eq!(words, [0, 15, 15, 2, 1 | (1 << 16), 0], "1540-1546");
        // 1551: GetBitmapBits(NULL) is bmWidthBytes * bmHeight.
        assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 0, 0), 30, "1551");
        // 1557-1561: into a bigger buffer, 30 zero bytes and the rest untouched.
        crate::guest::fill(&mut ctx.memory, BUF, 64, 0xaa);
        assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 64, BUF), 30, "1558");
        let mut want = vec![0u8; 30];
        want.extend([0xaa; 34]);
        assert_eq!(buf(ctx, 64), want, "1561");
        // 1563-1579: the same once selected into a memory DC.
        let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
        let old = gdi32::SelectObject(ctx, dc, hbm.into());
        let n = gdi32::GetObjectW(ctx, hbm.into(), 24, BM);
        assert_eq!(n, 24, "1566");
        assert_eq!(ctx.memory.read::<u32>(BM + 8), 15);
        assert_eq!(ctx.memory.read::<u32>(BM + 12), 2, "1571");
        crate::guest::fill(&mut ctx.memory, BUF, 64, 0xaa);
        assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 64, BUF), 30, "1577");
        assert_eq!(buf(ctx, 64), want, "1579");
        assert_eq!(gdi32::SelectObject(ctx, dc, old), hbm.into(), "1582");
        // 1585-1593: GetObject's buffer sizes.
        assert_eq!(gdi32::GetObjectW(ctx, hbm.into(), 48, BM), 24, "1586");
        assert_eq!(gdi32::GetObjectW(ctx, hbm.into(), 12, BM), 0, "1589");
        assert_eq!(gdi32::GetObjectW(ctx, hbm.into(), 0, BM), 0, "1592");
        assert_eq!(gdi32::GetObjectW(ctx, hbm.into(), 1, BM), 0, "1595");
    });
}

#[test]
fn create_bitmap_depths() {
    crate::test_util::in_own_process(concat!(module_path!(), "::create_bitmap_depths"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // NtGdiCreateBitmap: 1, 4, 8, 16, 24, 32 kept; other depths up to 32 round up; the
        // stride is get_bitmap_stride, ((10 * bpp + 15) >> 3) & ~1.
        for (asked, bpp, stride) in [
            (0, 4, 6),
            (1, 1, 2),
            (2, 4, 6),
            (4, 4, 6),
            (7, 8, 10),
            (8, 8, 10),
            (15, 16, 20),
            (16, 16, 20),
            (24, 24, 30),
            (32, 32, 40),
        ] {
            let hbm = gdi32::CreateBitmap(ctx, 10, 3, 1, asked, 0);
            assert!(!hbm.is_null(), "{asked} bits");
            assert_eq!(gdi32::GetObjectW(ctx, hbm.into(), 24, BM), 24);
            assert_eq!(
                ctx.memory.read::<u32>(BM + 12),
                stride,
                "{asked}: bmWidthBytes"
            );
            assert_eq!(ctx.memory.read::<u16>(BM + 18), bpp, "{asked}: bmBitsPixel");
            assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 0, 0), stride as i32 * 3);
        }
        // More than 32 bits, or other than one plane: ERROR_INVALID_PARAMETER.
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(gdi32::CreateBitmap(ctx, 10, 3, 1, 33, 0).is_null());
        assert_eq!(crate::kernel32::last_error(), 87);
        crate::kernel32::set_last_error(0xdead_beef);
        assert!(gdi32::CreateBitmap(ctx, 10, 3, 2, 8, 0).is_null());
        assert_eq!(crate::kernel32::last_error(), 87);
    });
}

#[test]
fn bitmap_bits_round_trip() {
    crate::test_util::in_own_process(concat!(module_path!(), "::bitmap_bits_round_trip"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // 24 bits, 3 x 2: 10-byte rows (9 bytes of pixels and one of padding, which Wine's
        // SetBitmapBits copies along and GetBitmapBits hands back).
        let rows: Vec<u8> = (1..=20).collect();
        assert!(crate::guest::write_bytes(&mut ctx.memory, BITS_IN, &rows));
        let hbm = gdi32::CreateBitmap(ctx, 3, 2, 1, 24, BITS_IN);
        assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 64, BUF), 20);
        assert_eq!(buf(ctx, 20), rows);
        // A count past the bitmap is the bitmap; a negative SetBitmapBits count its magnitude.
        assert_eq!(gdi32::GetBitmapBits(ctx, hbm, -1, BUF), 20);
        let ones = [0xeeu8; 20];
        assert!(crate::guest::write_bytes(&mut ctx.memory, BITS_IN, &ones));
        assert_eq!(gdi32::SetBitmapBits(ctx, hbm, -10, BITS_IN), 10);
        assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 20, BUF), 20);
        let mut want = vec![0xee; 10];
        want.extend(11..=20);
        assert_eq!(buf(ctx, 20), want);
        // A partial row: only its whole pixels (4 bytes: one 3-byte pixel).
        let zeros = [0u8; 20];
        assert!(crate::guest::write_bytes(&mut ctx.memory, BITS_IN, &zeros));
        assert_eq!(gdi32::SetBitmapBits(ctx, hbm, 14, BITS_IN), 14);
        assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 20, BUF), 20);
        let mut want = vec![0; 13];
        want.extend(14..=20);
        assert_eq!(buf(ctx, 20), want);
        // Part of the bits: the first count bytes, rows top-down.
        assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 12, BUF), 12);
        // NULL bits or an unknown bitmap.
        assert_eq!(gdi32::SetBitmapBits(ctx, hbm, 10, 0), 0);
        assert_eq!(gdi32::GetBitmapBits(ctx, HBITMAP::null(), 10, BUF), 0);
        // 32 bits: B, G, R, X in and out (X 0 here: our surfaces keep alpha there).
        let px: Vec<u8> = [0x10u8, 0x20, 0x30, 0, 0x40, 0x50, 0x60, 0].to_vec();
        assert!(crate::guest::write_bytes(&mut ctx.memory, BITS_IN, &px));
        let hbm = gdi32::CreateBitmap(ctx, 2, 1, 1, 32, BITS_IN);
        assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 8, BUF), 8);
        assert_eq!(buf(ctx, 8), px);
    });
}

#[test]
fn mono_source_takes_destination_colours() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::mono_source_takes_destination_colours"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // 8 x 1, bits 1111 0000.
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                BITS_IN,
                &[0xf0, 0]
            ));
            let mono = gdi32::CreateBitmap(ctx, 8, 1, 1, 1, BITS_IN);
            let src = gdi32::CreateCompatibleDC(ctx, HDC::null());
            gdi32::SelectObject(ctx, src, mono.into());
            // An 8 x 1 top-down 32-bit BI_RGB DIB section.
            let mut bi = Vec::new();
            for v in [40u32, 8, (-1i32) as u32] {
                bi.extend_from_slice(&v.to_le_bytes());
            }
            bi.extend_from_slice(&1u16.to_le_bytes());
            bi.extend_from_slice(&32u16.to_le_bytes());
            bi.extend_from_slice(&[0; 24]);
            assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
            let dst = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let dib = gdi32::CreateDIBSection(ctx, dst, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            gdi32::SelectObject(ctx, dst, dib);
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            // get_mono_dc_colors: 0 bits the text colour, 1 bits the background colour.
            gdi32::SetTextColor(ctx, dst, 0x0000ff); // red
            gdi32::SetBkColor(ctx, dst, 0xff0000); // blue
            assert!(gdi32::BitBlt(ctx, dst, 0, 0, 8, 1, src, 0, 0, SRCCOPY));
            let got: Vec<u32> = (0..8)
                .map(|i| ctx.memory.read::<u32>(bits + 4 * i) & 0xff_ffff)
                .collect();
            let (red, blue) = (0x00ff_0000, 0x0000_00ff);
            assert_eq!(got, [blue, blue, blue, blue, red, red, red, red]);
        },
    );
}

/// 32-bit device bitmaps keep their fourth byte both ways: Wine's NtGdiSetBitmapBits and
/// NtGdiGetBitmapBits copy the bytes raw, so an alpha channel set through CreateBitmap reaches
/// AlphaBlend (AC_SRC_ALPHA) and GetBitmapBits. Review of gdibmp-fixes bd7c7e94, item 1.
#[test]
fn bitmap_bits_keep_the_fourth_byte() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::bitmap_bits_keep_the_fourth_byte"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let px = [0x10u8, 0x20, 0x30, 0x80, 0x40, 0x50, 0x60, 0xc0];
            assert!(crate::guest::write_bytes(&mut ctx.memory, BITS_IN, &px));
            let hbm = gdi32::CreateBitmap(ctx, 2, 1, 1, 32, BITS_IN);
            assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 8, BUF), 8);
            assert_eq!(buf(ctx, 8), px);
            let px2 = [1u8, 2, 3, 0x7f, 4, 5, 6, 0];
            assert!(crate::guest::write_bytes(&mut ctx.memory, BITS_IN, &px2));
            assert_eq!(gdi32::SetBitmapBits(ctx, hbm, 8, BITS_IN), 8);
            assert_eq!(gdi32::GetBitmapBits(ctx, hbm, 8, BUF), 8);
            assert_eq!(buf(ctx, 8), px2);
        },
    );
}

/// 1-, 4- and 8-bit device bitmaps read through Wine's default colour tables
/// (dlls/win32u/dib.c get_default_color_table): a mono DDB's 1 bits are white to GetPixel, and
/// a 4- or 8-bit DDB source blits in table_4 / table_8 colours rather than black. Review of
/// gdibmp-fixes bd7c7e94, item 2.
#[test]
fn device_bitmaps_read_through_the_default_colour_tables() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::device_bitmaps_read_through_the_default_colour_tables"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            // Mono 8 x 1, bits 1111 0000: GetPixel white, then black.
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                BITS_IN,
                &[0xf0, 0]
            ));
            let mono = gdi32::CreateBitmap(ctx, 8, 1, 1, 1, BITS_IN);
            let mdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            gdi32::SelectObject(ctx, mdc, mono.into());
            assert_eq!(gdi32::GetPixel(ctx, mdc, 0, 0), 0x00ff_ffff);
            assert_eq!(gdi32::GetPixel(ctx, mdc, 4, 0), 0);
            // An 8 x 1 top-down 32-bit BI_RGB DIB section to blit into.
            let mut bi = Vec::new();
            for v in [40u32, 8, (-1i32) as u32] {
                bi.extend_from_slice(&v.to_le_bytes());
            }
            bi.extend_from_slice(&1u16.to_le_bytes());
            bi.extend_from_slice(&32u16.to_le_bytes());
            bi.extend_from_slice(&[0; 24]);
            assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
            let dst = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let dib = gdi32::CreateDIBSection(ctx, dst, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            gdi32::SelectObject(ctx, dst, dib);
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            let src = gdi32::CreateCompatibleDC(ctx, HDC::null());
            // 4 bits, 2 x 1: indexes 9 (table_4: pure red) and 15 (white).
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                BITS_IN,
                &[0x9f, 0]
            ));
            let b4 = gdi32::CreateBitmap(ctx, 2, 1, 1, 4, BITS_IN);
            gdi32::SelectObject(ctx, src, b4.into());
            assert!(gdi32::BitBlt(ctx, dst, 0, 0, 2, 1, src, 0, 0, SRCCOPY));
            let px = |ctx: &Context, i: u32| ctx.memory.read::<u32>(bits + 4 * i) & 0xff_ffff;
            assert_eq!((px(ctx, 0), px(ctx, 1)), (0x00ff_0000, 0x00ff_ffff));
            // 8 bits, 2 x 1: indexes 9 (table_8: RGB a6 ca f0, "cream") and 255 (white).
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                BITS_IN,
                &[9, 255, 0, 0]
            ));
            let b8 = gdi32::CreateBitmap(ctx, 2, 1, 1, 8, BITS_IN);
            gdi32::SelectObject(ctx, src, b8.into());
            assert!(gdi32::BitBlt(ctx, dst, 0, 0, 2, 1, src, 0, 0, SRCCOPY));
            assert_eq!((px(ctx, 0), px(ctx, 1)), (0x00a6_caf0, 0x00ff_ffff));
        },
    );
}

/// AlphaBlend with AC_SRC_ALPHA from a CreateBitmap(32, bits) source takes the alpha its bits
/// gave: a 0-alpha pixel leaves the destination, a 0xff one replaces it (issue 1497; Wine's
/// NtGdiCreateBitmap stores the bits raw).
#[test]
fn alpha_blend_reads_a_device_bitmaps_alpha() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::alpha_blend_reads_a_device_bitmaps_alpha"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let px = [0u8, 0, 0, 0, 0x30, 0x20, 0x10, 0xff];
            assert!(crate::guest::write_bytes(&mut ctx.memory, BITS_IN, &px));
            let hbm = gdi32::CreateBitmap(ctx, 2, 1, 1, 32, BITS_IN);
            let src = gdi32::CreateCompatibleDC(ctx, HDC::null());
            gdi32::SelectObject(ctx, src, hbm.into());
            // A 2 x 1 top-down 32-bit BI_RGB DIB section, both pixels 0x112233.
            let mut bi = Vec::new();
            for v in [40u32, 2, (-1i32) as u32] {
                bi.extend_from_slice(&v.to_le_bytes());
            }
            bi.extend_from_slice(&1u16.to_le_bytes());
            bi.extend_from_slice(&32u16.to_le_bytes());
            bi.extend_from_slice(&[0; 24]);
            assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
            let dst = gdi32::CreateCompatibleDC(ctx, HDC::null());
            let dib = gdi32::CreateDIBSection(ctx, dst, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            gdi32::SelectObject(ctx, dst, dib);
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            ctx.memory.write::<[u32; 2]>(bits, [0x0011_2233; 2]);
            // AC_SRC_OVER, SourceConstantAlpha 255, AC_SRC_ALPHA.
            let ftn = (255 << 16) | (1 << 24);
            assert!(crate::msimg32::AlphaBlend(
                ctx, dst, 0, 0, 2, 1, src, 0, 0, 2, 1, ftn
            ));
            let got = ctx.memory.read::<[u32; 2]>(bits).map(|v| v & 0xff_ffff);
            assert_eq!(got, [0x0011_2233, 0x0010_2030]);
        },
    );
}

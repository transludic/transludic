//! SetDIBits: Wine's dlls/gdi32/tests/bitmap.c test_SetDIBits (lines 4630-4730: scan line ranges
//! of bottom-up and top-down images into an 8x8 bottom-up DIB section) and test_dib_formats'
//! refusals (lines 1001, 1082, 1205-1208, 1231-1233). Expected values are Wine's test's.
// provenance: wine-data dlls/gdi32/tests/bitmap.c (ported checks: attribution only)

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, HDC},
};

const INFO: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const DATA: u32 = 0x3f_2000;
const FILL: u32 = 0xaaaa_aaaa;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A BITMAPINFOHEADER at INFO: w x h, `bpp` bits, `compression`.
fn header(ctx: &mut Context, w: i32, h: i32, bpp: u16, compression: u32) {
    ctx.memory.write::<[u32; 3]>(INFO, [40, w as u32, h as u32]);
    ctx.memory.write::<[u16; 2]>(INFO + 12, [1, bpp]);
    ctx.memory
        .write::<[u32; 6]>(INFO + 16, [compression, 0, 0, 0, 0, 0]);
}

fn set_height(ctx: &mut Context, h: i32) {
    ctx.memory.write::<i32>(INFO + 8, h);
}

fn set_dibits(ctx: &mut Context, hbm: gdi32::HBITMAP, start: u32, lines: u32, usage: u32) -> u32 {
    gdi32::SetDIBits(
        ctx,
        HDC::null(),
        hbm,
        start,
        lines,
        Ptr::new(DATA),
        Ptr::new(INFO),
        usage,
    )
}

/// The 8x8 DIB section's 64 pixels against `expect` (None: still 0xaaaaaaaa), then refilled.
fn check(ctx: &mut Context, bits: u32, what: &str, expect: impl Fn(u32) -> Option<u32>) {
    for i in 0..64u32 {
        let got = ctx.memory.read::<u32>(bits + i * 4);
        assert_eq!(got, expect(i).unwrap_or(FILL), "{what}: pixel {i}");
        ctx.memory.write::<u32>(bits + i * 4, FILL);
    }
}

/// inverted_data[120 - (i & ~7) + (i & 7)] = i: data's rows upside down.
fn inverted(k: u32) -> u32 {
    120u32.wrapping_sub(k & !7).wrapping_add(k & 7)
}

#[test]
fn set_dibits_scan_ranges() {
    crate::test_util::in_own_process(concat!(module_path!(), "::set_dibits_scan_ranges"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        header(ctx, 8, 8, 32, 0);
        let dib = gdi32::CreateDIBSection(
            ctx,
            HDC::null(),
            Ptr::new(INFO),
            0,
            Ptr::new(BITS_OUT),
            0,
            0,
        );
        assert!(!dib.is_null());
        let bits = ctx.memory.read::<u32>(BITS_OUT);
        for i in 0..64u32 {
            ctx.memory.write::<u32>(bits + i * 4, FILL);
        }
        for i in 0..128u32 {
            ctx.memory.write::<u32>(DATA + i * 4, i);
        }

        // b-u -> b-u (4663-4690).
        assert_eq!(set_dibits(ctx, dib, 0, 8, 0), 8);
        check(ctx, bits, "bu 0/8", Some);
        // DIB_PAL_COLORS of a 32-bit image: no table (biClrUsed 0 above 8 bits), the same pixels.
        assert_eq!(set_dibits(ctx, dib, 0, 8, 1), 8);
        check(ctx, bits, "bu 0/8 DIB_PAL_COLORS", Some);
        assert_eq!(set_dibits(ctx, dib, 1, 5, 0), 5);
        check(ctx, bits, "bu 1/5", |i| (8..48).contains(&i).then(|| i - 8));
        set_height(ctx, 16);
        assert_eq!(set_dibits(ctx, dib, 1, 12, 0), 12);
        check(ctx, bits, "bu16 1/12", |i| (i < 40).then_some(i + 56));
        set_height(ctx, 5);
        assert_eq!(set_dibits(ctx, dib, 1, 2, 0), 2);
        check(ctx, bits, "bu5 1/2", |i| {
            (32..48).contains(&i).then(|| i - 32)
        });

        // t-d -> b-u (4694-4730): the expected pixels are inverted_data's.
        let inv = |at: u32| move |i: u32| Some(inverted(at + i));
        set_height(ctx, -8);
        assert_eq!(set_dibits(ctx, dib, 0, 8, 0), 8);
        check(ctx, bits, "td 0/8", |i| inv(64)(i));
        assert_eq!(set_dibits(ctx, dib, 1, 5, 0), 5);
        check(ctx, bits, "td 1/5", |i| {
            (8..48).contains(&i).then(|| inverted(88 + i - 8))
        });
        set_height(ctx, -16);
        assert_eq!(set_dibits(ctx, dib, 1, 12, 0), 12);
        check(ctx, bits, "td16 1/12", |i| {
            (i < 40).then(|| inverted(88 + i))
        });
        assert_eq!(set_dibits(ctx, dib, 4, 12, 0), 12);
        check(ctx, bits, "td16 4/12", |i| inv(64)(i));
        assert_eq!(set_dibits(ctx, dib, 5, 12, 0), 12);
        check(ctx, bits, "td16 5/12", |i| inv(56)(i));
    });
}

#[test]
fn set_dibits_refusals() {
    crate::test_util::in_own_process(concat!(module_path!(), "::set_dibits_refusals"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // The test's CreateCompatibleBitmap of the (32-bit) screen DC.
        let hbmp = gdi32::CreateBitmap(ctx, 10, 10, 1, 32, 0);
        let hbmp_mono = gdi32::CreateBitmap(ctx, 10, 10, 1, 1, 0);
        // A plain BI_RGB image is taken (1001), whatever biPlanes says.
        header(ctx, 2, 2, 1, 0);
        ctx.memory.write::<u16>(INFO + 12, 7);
        assert_eq!(set_dibits(ctx, hbmp, 0, 1, 0), 1);
        // A 32-bit image with DIB_PAL_COLORS is taken too (1001: "SetDIBits failed for 32/1/0/1").
        header(ctx, 2, 2, 32, 0);
        assert_eq!(set_dibits(ctx, hbmp, 0, 1, 1), 1);
        // BI_BITFIELDS with zero masks (1082).
        header(ctx, 2, 2, 16, 3);
        assert_eq!(set_dibits(ctx, hbmp, 0, 1, 0), 0);
        // DIB_PAL_COLORS+1 only into a 1-bit bitmap (1205-1208); +2 never (1231-1233).
        header(ctx, 2, 2, 1, 0);
        assert_eq!(set_dibits(ctx, hbmp, 0, 1, 2), 0);
        assert_eq!(set_dibits(ctx, hbmp_mono, 0, 1, 2), 1);
        assert_eq!(set_dibits(ctx, hbmp, 0, 1, 3), 0);
        assert_eq!(set_dibits(ctx, hbmp_mono, 0, 1, 3), 0);
        // Not a bitmap.
        assert_eq!(
            set_dibits(ctx, gdi32::HBITMAP::from_raw(0xdead), 0, 1, 0),
            0
        );
    });
}

/// DIB_PAL_INDICES: the image's table is black/white whatever bmiColors holds (dlls/win32u/dib.c
/// bitmapinfo_from_user_bitmapinfo), so into a black/white 1-bit DIB section the bits are copied
/// even though bmiColors says white/black.
#[test]
fn set_dibits_pal_indices_black_white() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_dibits_pal_indices_black_white"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            header(ctx, 8, 2, 1, 0);
            ctx.memory
                .write::<[u32; 2]>(INFO + 40, [0x000000, 0xffffff]);
            let dib = gdi32::CreateDIBSection(
                ctx,
                HDC::null(),
                Ptr::new(INFO),
                0,
                Ptr::new(BITS_OUT),
                0,
                0,
            );
            assert!(!dib.is_null());
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            ctx.memory.write::<[u32; 2]>(bits, [0, 0]);
            ctx.memory
                .write::<[u32; 2]>(INFO + 40, [0xffffff, 0x000000]);
            ctx.memory.write::<[u32; 2]>(DATA, [0x5a, 0xa5]);
            assert_eq!(set_dibits(ctx, dib, 0, 2, 2), 2);
            assert_eq!(ctx.memory.read::<u8>(bits), 0x5a);
            assert_eq!(ctx.memory.read::<u8>(bits + 4), 0xa5);
        },
    );
}

/// A 32-bit BI_BITFIELDS DIB section whose masks put red in the low byte (R=0xff, G=0xff00,
/// B=0xff0000): SetDIBits and SetDIBitsToDevice pack each colour through the destination's
/// masks (Wine: dlls/win32u/dibdrv/primitives.c convert_to_32 with put_field of each mask;
/// BITMAPINFOHEADER BI_BITFIELDS: each colour's bits are where its mask says), so a BI_RGB
/// red pixel (0x00ff0000, B,G,R,X bytes) lands as 0x000000ff and blue as 0x00ff0000.
#[test]
fn set_dibits_into_bitfields_masks() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::set_dibits_into_bitfields_masks"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            header(ctx, 3, 1, 32, 3);
            ctx.memory
                .write::<[u32; 3]>(INFO + 40, [0x0000ff, 0x00ff00, 0xff0000]);
            let dib = gdi32::CreateDIBSection(
                ctx,
                HDC::null(),
                Ptr::new(INFO),
                0,
                Ptr::new(BITS_OUT),
                0,
                0,
            );
            assert!(!dib.is_null());
            let bits = ctx.memory.read::<u32>(BITS_OUT);
            // Source: a BI_RGB 3x1 image, red, green, blue.
            header(ctx, 3, 1, 32, 0);
            ctx.memory
                .write::<[u32; 3]>(DATA, [0x00ff_0000, 0x0000_ff00, 0x0000_00ff]);
            let want = [0x0000_00ff, 0x0000_ff00, 0x00ff_0000];
            assert_eq!(set_dibits(ctx, dib, 0, 1, 0), 1);
            assert_eq!(ctx.memory.read::<[u32; 3]>(bits), want, "SetDIBits");

            ctx.memory.write::<[u32; 3]>(bits, [FILL; 3]);
            let hdc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            gdi32::SelectObject(ctx, hdc, dib);
            let n = gdi32::SetDIBitsToDevice(
                ctx,
                hdc,
                0,
                0,
                3,
                1,
                0,
                0,
                0,
                1,
                Ptr::new(DATA),
                Ptr::new(INFO),
                0,
            );
            assert_eq!(n, 1);
            assert_eq!(ctx.memory.read::<[u32; 3]>(bits), want, "SetDIBitsToDevice");
        },
    );
}

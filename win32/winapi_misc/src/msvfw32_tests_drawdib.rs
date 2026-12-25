//! DrawDibOpen/Begin/Draw/End/Close tests (Wine: dlls/msvfw32/tests/drawdib.c).

use runtime::Context;

use super::*;
use crate::{Ptr, gdi32, kernel32};

const BUF: u32 = 0x3f_0000;
const SRC_BMI: u32 = BUF + 0x1000;
const SRC_BITS: u32 = BUF + 0x2000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn write_bmi32(ctx: &mut Context, addr: u32, w: i32, h: i32, size_image: u32, comp: u32) {
    let mut bi = Vec::new();
    for v in [40u32, w as u32, h as u32] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&32u16.to_le_bytes());
    for v in [comp, size_image, 0, 0, 0, 0] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, &bi));
}

#[test]
fn drawdib_lifecycle_and_validation() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::drawdib_lifecycle_and_validation"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;

            // Invalid handles fail cleanly.
            assert!(!DrawDibClose(ctx, 0));
            assert!(!DrawDibEnd(ctx, 0));
            assert!(!DrawDibBegin(ctx, 0x9999, 0, -1, -1, SRC_BMI, 16, 12, 0));

            let hdd = DrawDibOpen(ctx);
            assert_ne!(hdd, 0);

            let hdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            write_bmi32(ctx, BUF, 16, 12, 0, 0);
            let dib =
                gdi32::CreateDIBSection(ctx, hdc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x100), 0, 0);
            assert!(!dib.is_null());
            gdi32::SelectObject(ctx, hdc, dib);
            let dst_bits = ctx.memory.read::<u32>(BUF + 0x100);
            assert_ne!(dst_bits, 0);

            // Reject negative/zero width/height and compressed DIBs.
            for (w, h, comp) in [
                (16, -12, 0),
                (-16, 12, 0),
                (-16, -12, 0),
                (0, 0, 0),
                (0, 12, 0),
                (16, 0, 0),
                (16, 12, u32::from_le_bytes(*b"cvid")),
            ] {
                write_bmi32(ctx, SRC_BMI, w, h, 0, comp);
                assert!(
                    !DrawDibDraw(
                        ctx,
                        hdd,
                        hdc.to_raw(),
                        0,
                        0,
                        -1,
                        -1,
                        SRC_BMI,
                        SRC_BITS,
                        0,
                        0,
                        w,
                        h,
                        0
                    ),
                    "expected failure for ({w}, {h}, comp={comp:#x})"
                );
            }

            assert!(DrawDibEnd(ctx, hdd));
            assert!(DrawDibClose(ctx, hdd));
            assert!(!DrawDibClose(ctx, hdd));
        },
    );
}

#[test]
fn drawdib_draw_copies_pixels_and_ignores_bi_size_image() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::drawdib_draw_copies_pixels_and_ignores_bi_size_image"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;

            let hdc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            // 16x12 bottom-up destination DIBSection.
            write_bmi32(ctx, BUF, 16, 12, 0, 0);
            let dib =
                gdi32::CreateDIBSection(ctx, hdc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x100), 0, 0);
            assert!(!dib.is_null());
            gdi32::SelectObject(ctx, hdc, dib);
            let dst_bits = ctx.memory.read::<u32>(BUF + 0x100);

            let src_data = vec![0x88u8; 16 * 12 * 4];
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                SRC_BITS,
                &src_data
            ));

            let hdd = DrawDibOpen(ctx);
            assert_ne!(hdd, 0);

            // Half-height (16x6) DIB with zero, insufficient (4), and oversized biSizeImage
            // must all draw identically into the top 6 rows (stored rows 6..12 in bottom-up dst).
            for size_image in [0u32, 4, 16 * 12 * 4] {
                let ff = vec![0xffu8; 16 * 12 * 4];
                assert!(crate::guest::write_bytes(&mut ctx.memory, dst_bits, &ff));
                write_bmi32(ctx, SRC_BMI, 16, 6, size_image, 0);
                assert!(DrawDibDraw(
                    ctx,
                    hdd,
                    hdc.to_raw(),
                    0,
                    0,
                    -1,
                    -1,
                    SRC_BMI,
                    SRC_BITS,
                    0,
                    0,
                    16,
                    6,
                    0
                ));
                let out = crate::guest::bytes(&ctx.memory, dst_bits, 16 * 12 * 4).unwrap();
                // Bottom 6 rows of bottom-up dst (stored bytes 0..6*64) remain 0xff.
                assert!(
                    out[..6 * 64].iter().all(|&b| b == 0xff),
                    "size_image={size_image}: bottom rows overwritten"
                );
                // Top 6 rows of bottom-up dst (stored bytes 6*64..12*64) become 0x88.
                assert!(
                    out[6 * 64..].iter().all(|&b| b == 0x88),
                    "size_image={size_image}: top rows not drawn"
                );
            }

            assert!(DrawDibClose(ctx, hdd));
        },
    );
}

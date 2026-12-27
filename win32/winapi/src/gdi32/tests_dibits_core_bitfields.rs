// SPDX-License-Identifier: Apache-2.0
//! GetDIBits with BITMAPCOREHEADER (12-byte header + RGBTRIPLE color table) and cross-depth
//! BI_BITFIELDS (default 5-5-5 / 8-8-8 masks, ignoring caller bmiColors).
// Wine: dlls/gdi32/tests/bitmap.c (lines 555..580, 960..1105)

use super::*;
use crate::{Ptr, gdi32};

const BI: u32 = 0x3f_0000;
const BITS_OUT: u32 = 0x3f_1000;
const INFO: u32 = 0x3f_2000;
const DATA: u32 = 0x3f_3000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn write_info_header(
    ctx: &mut Context,
    at: u32,
    width: i32,
    height: i32,
    bpp: u16,
    compression: u32,
) {
    let mut bi = Vec::new();
    bi.extend_from_slice(&40u32.to_le_bytes());
    bi.extend_from_slice(&width.to_le_bytes());
    bi.extend_from_slice(&height.to_le_bytes());
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&bpp.to_le_bytes());
    bi.extend_from_slice(&compression.to_le_bytes());
    bi.extend_from_slice(&[0; 20]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, at, &bi));
}

#[test]
fn get_dibits_bitmapcoreheader_and_dibsection_roundtrip() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::get_dibits_bitmapcoreheader_and_dibsection_roundtrip"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
            // 16x16 1-bit DIB section with custom RGBQUAD palette: [red, blue].
            write_info_header(ctx, BI, 16, 16, 1, BI_RGB);
            // RGBQUAD: B, G, R, 0
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                BI + 40,
                &[0, 0, 0xff, 0, 0xff, 0, 0, 0],
            ));
            let hdib = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            assert!(!hdib.is_null());
            let src_bits = ctx.memory.read::<u32>(BITS_OUT);
            assert!(crate::guest::fill(&mut ctx.memory, src_bits, 64, 0xaa));

            // Query into BITMAPCOREHEADER (12 bytes): fills bcWidth, bcHeight, bcPlanes, bcBitCount,
            // leaving trailing bytes untouched.
            assert!(crate::guest::fill(&mut ctx.memory, INFO, 128, 0x55));
            ctx.memory.write::<u32>(INFO, 12);
            ctx.memory.write::<u16>(INFO + 10, 0);
            assert_eq!(GetDIBits(ctx, dc, hdib, 0, 16, 0, INFO, 0), 16);
            assert_eq!(ctx.memory.read::<[u16; 4]>(INFO + 4), [16, 16, 1, 1]);
            assert_eq!(ctx.memory.read::<[u8; 8]>(INFO + 12), [0x55; 8]);

            // Read bits + RGBTRIPLE color table into BITMAPCOREINFO.
            assert!(crate::guest::fill(&mut ctx.memory, DATA, 64, 0));
            assert_eq!(GetDIBits(ctx, dc, hdib, 0, 16, DATA, INFO, 0), 16);
            // RGBTRIPLEs: [0, 0, 0xff], [0xff, 0, 0], and sentinel bytes past offset 18 untouched
            // (ensuring biSizeImage / biClrUsed are not written at +20 / +32!).
            assert_eq!(
                ctx.memory.read::<[u8; 6]>(INFO + 12),
                [0, 0, 0xff, 0xff, 0, 0]
            );
            assert_eq!(ctx.memory.read::<[u8; 24]>(INFO + 18), [0x55; 24]);
            assert_eq!(ctx.memory.read::<[u8; 4]>(DATA), [0xaa, 0xaa, 0, 0]);

            // Round-trip through CreateDIBSection with BITMAPCOREINFO (bitmap.c:573).
            let hcore =
                gdi32::CreateDIBSection(ctx, dc, Ptr::new(INFO), 0, Ptr::new(BITS_OUT + 4), 0, 0);
            assert!(!hcore.is_null());
            assert!(crate::guest::fill(&mut ctx.memory, INFO + 12, 6, 0));
            assert_eq!(GetDIBits(ctx, dc, hcore, 0, 16, DATA, INFO, 0), 16);
            assert_eq!(
                ctx.memory.read::<[u8; 6]>(INFO + 12),
                [0, 0, 0xff, 0xff, 0, 0]
            );

            // DIB_PAL_COLORS with BITMAPCOREHEADER writes u16 indices at +12.
            assert!(crate::guest::fill(&mut ctx.memory, INFO + 12, 8, 0x77));
            assert_eq!(GetDIBits(ctx, dc, hdib, 0, 0, 0, INFO, DIB_PAL_COLORS), 1);
            assert_eq!(ctx.memory.read::<[u16; 3]>(INFO + 12), [0, 1, 0x7777]);

            gdi32::DeleteObject(ctx, hcore);
            gdi32::DeleteObject(ctx, hdib);
            gdi32::DeleteDC(ctx, dc);
        },
    );
}

#[test]
fn get_dibits_cross_depth_bitfields() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::get_dibits_cross_depth_bitfields"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());

            // 2x2 32-bit DIB section with bright red (0x00ff0000) and bright blue (0x000000ff).
            write_info_header(ctx, BI, 2, 2, 32, BI_RGB);
            let hbm32 = gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT), 0, 0);
            assert!(!hbm32.is_null());
            let bits32 = ctx.memory.read::<u32>(BITS_OUT);
            ctx.memory
                .write::<[u32; 4]>(bits32, [0x00ff_0000, 0x0000_00ff, 0x0000_ff00, 0x00ff_ffff]);

            // Cross-depth 32 -> 16 BI_BITFIELDS with garbage/zero masks in caller bmiColors:
            // succeeds, converts using default 5-5-5 masks, and writes 5-5-5 masks to +40.
            for init_mask in [[0u32; 3], [0xaaaa_aaaa; 3]] {
                write_info_header(ctx, INFO, 2, 2, 16, BI_BITFIELDS);
                ctx.memory.write::<[u32; 3]>(INFO + 40, init_mask);
                assert!(crate::guest::fill(&mut ctx.memory, DATA, 16, 0x55));
                assert_eq!(GetDIBits(ctx, dc, hbm32, 0, 2, DATA, INFO, 0), 2);
                assert_eq!(
                    ctx.memory.read::<[u32; 3]>(INFO + 40),
                    [0x7c00, 0x03e0, 0x001f]
                );
                assert_eq!(
                    ctx.memory.read::<[u16; 4]>(DATA),
                    [0x7c00, 0x001f, 0x03e0, 0x7fff]
                );
                // 0 lines / NULL bits also succeeds (bitmap.c:962, 1059, 1102).
                ctx.memory.write::<[u32; 3]>(INFO + 40, init_mask);
                assert_eq!(GetDIBits(ctx, dc, hbm32, 0, 0, DATA, INFO, 0), 1);
                assert_eq!(
                    ctx.memory.read::<[u32; 3]>(INFO + 40),
                    [0x7c00, 0x03e0, 0x001f]
                );
                ctx.memory.write::<[u32; 3]>(INFO + 40, init_mask);
                assert_eq!(GetDIBits(ctx, dc, hbm32, 0, 2, 0, INFO, 0), 1);
                assert_eq!(
                    ctx.memory.read::<[u32; 3]>(INFO + 40),
                    [0x7c00, 0x03e0, 0x001f]
                );
            }

            // DIB_PAL_COLORS with 16bpp or 32bpp BI_BITFIELDS also succeeds (bitmap.c:962/1023).
            for (bpp, want_masks) in [
                (16u16, [0x7c00u32, 0x03e0, 0x001f]),
                (32u16, [0x00ff_0000, 0x0000_ff00, 0x0000_00ff]),
            ] {
                write_info_header(ctx, INFO, 2, 2, bpp, BI_BITFIELDS);
                ctx.memory.write::<[u32; 3]>(INFO + 40, [0xaaaa_aaaa; 3]);
                assert_eq!(
                    GetDIBits(ctx, dc, hbm32, 0, 2, DATA, INFO, DIB_PAL_COLORS),
                    2
                );
                assert_eq!(ctx.memory.read::<[u32; 3]>(INFO + 40), want_masks);
            }

            // Cross-depth 16 -> 32 BI_BITFIELDS writes default 8-8-8 masks and converts pixels.
            write_info_header(ctx, BI, 2, 1, 16, BI_RGB);
            let hbm16 =
                gdi32::CreateDIBSection(ctx, dc, Ptr::new(BI), 0, Ptr::new(BITS_OUT + 8), 0, 0);
            assert!(!hbm16.is_null());
            let bits16 = ctx.memory.read::<u32>(BITS_OUT + 8);
            ctx.memory.write::<[u16; 2]>(bits16, [0x7c00, 0x001f]);
            write_info_header(ctx, INFO, 2, 1, 32, BI_BITFIELDS);
            ctx.memory.write::<[u32; 3]>(INFO + 40, [0; 3]);
            assert_eq!(GetDIBits(ctx, dc, hbm16, 0, 1, DATA, INFO, 0), 1);
            assert_eq!(
                ctx.memory.read::<[u32; 3]>(INFO + 40),
                [0x00ff_0000, 0x0000_ff00, 0x0000_00ff]
            );
            assert_eq!(
                ctx.memory.read::<[u32; 2]>(DATA),
                [0x00ff_0000, 0x0000_00ff]
            );

            gdi32::DeleteObject(ctx, hbm16);
            gdi32::DeleteObject(ctx, hbm32);
            gdi32::DeleteDC(ctx, dc);
        },
    );
}

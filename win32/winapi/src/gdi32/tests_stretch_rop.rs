//! StretchDIBits ternary ROP3 support and 32bpp->1bpp DDB raw pixel background comparison
//! (Wine: dlls/gdi32/tests/bitmap.c test_StretchBlt and test_StretchDIBits).

use runtime::Context;

use crate::{Ptr, gdi32, kernel32};

const BUF: u32 = 0x3f_0000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn write_bmi32(ctx: &mut Context, addr: u32, w: i32, h: i32) {
    let mut bi = Vec::new();
    for v in [40u32, w as u32, h as u32] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&32u16.to_le_bytes());
    bi.extend_from_slice(&[0u8; 24]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, addr, &bi));
}

#[test]
fn stretch_dibits_rop3_all_standard_rops() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::stretch_dibits_rop3_all_standard_rops"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dc = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            write_bmi32(ctx, BUF, 2, -2);
            let bmp =
                gdi32::CreateDIBSection(ctx, dc, Ptr::new(BUF), 0, Ptr::new(BUF + 0x100), 0, 0);
            assert!(!bmp.is_null());
            gdi32::SelectObject(ctx, dc, bmp);
            let dst_bits = ctx.memory.read::<u32>(BUF + 0x100);
            assert_ne!(dst_bits, 0);

            let brush = gdi32::CreateSolidBrush(ctx, gdi32::COLORREF(0x1234_5678));
            gdi32::SelectObject(ctx, dc, brush);

            let src_bmi = BUF + 0x200;
            let src_bits = BUF + 0x300;
            write_bmi32(ctx, src_bmi, 2, 1);
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                src_bits,
                &0xFEDC_BA98u32.to_le_bytes()
            ));
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                src_bits + 4,
                &0u32.to_le_bytes()
            ));

            let cases: &[(u32, u32)] = &[
                (0x00CC_0020, 0xFEDC_BA98), // SRCCOPY
                (0x00EE_0086, 0xFFFF_FFFF), // SRCPAINT
                (0x0088_00C6, 0x8888_8888), // SRCAND
                (0x0066_0046, 0x7777_7777), // SRCINVERT
                (0x0044_0328, 0x7654_3210), // SRCERASE
                (0x0033_0008, 0x0123_4567), // NOTSRCCOPY
                (0x0011_00A6, 0x0000_0000), // NOTSRCERASE
                (0x00C0_00CA, 0x0058_1210), // MERGECOPY
                (0x00BB_0226, 0x89AB_CDEF), // MERGEPAINT
                (0x00F0_0021, 0x0078_5634), // PATCOPY
                (0x00FB_0A09, 0x89FB_DFFF), // PATPAINT
                (0x005A_0049, 0x89D3_9BDB), // PATINVERT
                (0x0055_0009, 0x7654_3210), // DSTINVERT
                (0x0000_0042, 0x0000_0000), // BLACKNESS
                (0x00FF_0062, 0xFFFF_FFFF), // WHITENESS
            ];
            for &(rop, expected) in cases {
                assert!(crate::guest::write_bytes(
                    &mut ctx.memory,
                    dst_bits,
                    &0x89AB_CDEFu32.to_le_bytes()
                ));
                let ret = gdi32::StretchDIBits(
                    ctx, dc, 0, 0, 2, 1, 0, 0, 1, 1, src_bits, src_bmi, 0, rop,
                );
                assert_eq!(ret, 1, "rop {rop:#08x} return");
                let got = ctx.memory.read::<u32>(dst_bits);
                assert_eq!(got, expected, "rop {rop:#08x}: got {got:#010x}");
            }
        },
    );
}

#[test]
fn stretch_blt_32bpp_to_mono_checks_high_byte() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::stretch_blt_32bpp_to_mono_checks_high_byte"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let hdc_dst = gdi32::CreateCompatibleDC(ctx, gdi32::HDC::null());
            let bmp_dst = gdi32::CreateBitmap(ctx, 1, 1, 1, 1, 0);
            gdi32::SelectObject(ctx, hdc_dst, bmp_dst);

            let hdc_src = gdi32::CreateCompatibleDC(ctx, hdc_dst);
            write_bmi32(ctx, BUF, 1, 1);
            let bmp_src = gdi32::CreateDIBSection(
                ctx,
                hdc_src,
                Ptr::new(BUF),
                0,
                Ptr::new(BUF + 0x100),
                0,
                0,
            );
            gdi32::SelectObject(ctx, hdc_src, bmp_src);
            let src_bits = ctx.memory.read::<u32>(BUF + 0x100);

            // Non-zero 4th byte must NOT match SetBkColor(0x00ffffff).
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                src_bits,
                &0x0FFF_FFFFu32.to_le_bytes()
            ));
            gdi32::SetBkColor(ctx, hdc_src, 0x00FF_FFFF);
            assert!(gdi32::StretchBlt(
                ctx,
                hdc_dst,
                0,
                0,
                1,
                1,
                hdc_src,
                0,
                0,
                1,
                1,
                0x00CC_0020
            ));
            gdi32::SetBkColor(ctx, hdc_src, 0x0000_00FF);
            assert!(gdi32::StretchBlt(
                ctx,
                hdc_src,
                0,
                0,
                1,
                1,
                hdc_dst,
                0,
                0,
                1,
                1,
                0x00CC_0020
            ));
            assert_eq!(gdi32::GetPixel(ctx, hdc_src, 0, 0), 0);

            // Zero 4th byte DOES match SetBkColor(0x00ffffff) -> bit 1 -> bk_color on blt back.
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                src_bits,
                &0x00FF_FFFFu32.to_le_bytes()
            ));
            gdi32::SetBkColor(ctx, hdc_src, 0x00FF_FFFF);
            assert!(gdi32::StretchBlt(
                ctx,
                hdc_dst,
                0,
                0,
                1,
                1,
                hdc_src,
                0,
                0,
                1,
                1,
                0x00CC_0020
            ));
            gdi32::SetBkColor(ctx, hdc_src, 0x0000_00FF);
            assert!(gdi32::StretchBlt(
                ctx,
                hdc_src,
                0,
                0,
                1,
                1,
                hdc_dst,
                0,
                0,
                1,
                1,
                0x00CC_0020
            ));
            assert_eq!(gdi32::GetPixel(ctx, hdc_src, 0, 0), 0x0000_00FF);
        },
    );
}

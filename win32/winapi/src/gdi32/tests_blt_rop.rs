//! BitBlt and StretchBlt with ternary raster operations other than SRCCOPY. Ported from Wine's
//! dlls/gdi32/tests/bitmap.c test_BitBlt (check_BitBlt_pixel rows, 3057-3071) and
//! test_StretchBlt (check_StretchBlt_pixel rows): 1x1 32-bit DIB sections, source 0xFEDCBA98,
//! destination 0x89ABCDEF, CreateSolidBrush(0x12345678) selected into the destination DC.

use runtime::Context;

use crate::{
    Ptr,
    gdi32::{self, COLORREF, HDC},
};

const BI: u32 = 0x3f_2000;
const BITS_PTR: u32 = 0x3f_3000;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x38_0000, 0x4_0000);
    crate::kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

/// A 1x1 32-bit DIB section selected into a new memory DC: (DC, bits address).
fn dib_dc(ctx: &mut Context) -> (HDC, u32) {
    let mut bi = Vec::new();
    for v in [40u32, 1, 1] {
        bi.extend_from_slice(&v.to_le_bytes());
    }
    bi.extend_from_slice(&1u16.to_le_bytes());
    bi.extend_from_slice(&32u16.to_le_bytes());
    bi.extend_from_slice(&[0, 0, 0, 0, 4, 0, 0, 0]);
    bi.extend_from_slice(&[0; 16]);
    assert!(crate::guest::write_bytes(&mut ctx.memory, BI, &bi));
    let h = gdi32::CreateDIBSection(ctx, HDC::null(), Ptr::new(BI), 0, Ptr::new(BITS_PTR), 0, 0);
    assert!(!h.is_null());
    let dc = gdi32::CreateCompatibleDC(ctx, HDC::null());
    gdi32::SelectObject(ctx, dc, h);
    (dc, ctx.memory.read::<u32>(BITS_PTR))
}

/// bitmap.c 3057-3071: (rop, expected) for check_BitBlt_pixel and check_StretchBlt_pixel.
const ROWS: [(u32, u32); 15] = [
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

#[test]
fn bitblt_and_stretchblt_rops() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::bitblt_and_stretchblt_rops"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (dst, dst_bits) = dib_dc(ctx);
            let (src, src_bits) = dib_dc(ctx);
            let brush = gdi32::CreateSolidBrush(ctx, COLORREF(0x1234_5678));
            gdi32::SelectObject(ctx, dst, brush);
            for stretch in [false, true] {
                for (rop, want) in ROWS {
                    ctx.memory.write::<u32>(src_bits, 0xFEDC_BA98);
                    ctx.memory.write::<u32>(dst_bits, 0x89AB_CDEF);
                    if stretch {
                        // check_StretchBlt_pixel: 2x1 from 1x1 (the second pixel clipped).
                        gdi32::StretchBlt(ctx, dst, 0, 0, 2, 1, src, 0, 0, 1, 1, rop);
                    } else {
                        gdi32::BitBlt(ctx, dst, 0, 0, 1, 1, src, 0, 0, rop);
                    }
                    let got = ctx.memory.read::<u32>(dst_bits);
                    assert_eq!(
                        got, want,
                        "stretch {stretch} rop {rop:#08x}: got {got:#010x}"
                    );
                }
            }
            // NOMIRRORBITMAP and CAPTUREBLT don't change what is drawn (win32u bitblt.c
            // NtGdiStretchBlt clears the first; the dib driver reads (rop >> 16) & 0xff).
            for flag in [0x8000_0000u32, 0x4000_0000] {
                ctx.memory.write::<u32>(dst_bits, 0x89AB_CDEF);
                assert!(gdi32::BitBlt(
                    ctx,
                    dst,
                    0,
                    0,
                    1,
                    1,
                    src,
                    0,
                    0,
                    0x00CC_0020 | flag
                ));
                assert_eq!(
                    ctx.memory.read::<u32>(dst_bits),
                    0xFEDC_BA98,
                    "flag {flag:#x}"
                );
                ctx.memory.write::<u32>(dst_bits, 0x89AB_CDEF);
                assert!(gdi32::BitBlt(
                    ctx,
                    dst,
                    0,
                    0,
                    1,
                    1,
                    src,
                    0,
                    0,
                    0x00EE_0086 | flag
                ));
                assert_eq!(
                    ctx.memory.read::<u32>(dst_bits),
                    0xFFFF_FFFF,
                    "flag {flag:#x}"
                );
            }
        },
    );
}

/// The ROP3 evaluator against the truth-table definitions (Microsoft docs, "Ternary Raster
/// Operations"): every code that names one input is that input or its inverse.
#[test]
fn rop3_truth_table() {
    use super::fill::rop3;
    let (p, s, d) = (0xF0F0_F0F0u32, 0xCCCC_CCCC, 0xAAAA_AAAA);
    for code in 0..=255u8 {
        assert_eq!(
            rop3(code, p, s, d) & 0xff,
            u32::from(code),
            "code {code:#04x}"
        );
    }
}

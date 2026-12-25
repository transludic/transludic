// SPDX-License-Identifier: Apache-2.0
//! Tests for CreateBitmapIndirect, CreateDiscardableBitmap, and CreateCompatibleDC selecting the
//! stock 1x1 monochrome default bitmap (Wine bitmap.c:2777..2870).

use runtime::Context;

use crate::{
    gdi32::{
        self, CreateBitmap, CreateBitmapIndirect, CreateCompatibleBitmap, CreateCompatibleDC,
        CreateDiscardableBitmap, DeleteDC, DeleteObject, GetCurrentObject, GetObjectW, HDC,
        SelectObject,
    },
    kernel32,
};

const OBJ_BITMAP: u32 = 7;

fn setup() -> Context {
    let mut ctx = crate::test_util::context_of(4 << 20);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x10_0000);
    kernel32::mappings().set_limit(4 << 20);
    ctx.memory.null_page = false;
    ctx
}

fn write_bitmap_struct(
    ctx: &mut Context,
    addr: u32,
    bm_type: i32,
    width: i32,
    height: i32,
    width_bytes: i32,
    planes: u16,
    bpp: u16,
    bits: u32,
) {
    let mut buf = [0u8; 24];
    buf[0..4].copy_from_slice(&bm_type.to_le_bytes());
    buf[4..8].copy_from_slice(&width.to_le_bytes());
    buf[8..12].copy_from_slice(&height.to_le_bytes());
    buf[12..16].copy_from_slice(&width_bytes.to_le_bytes());
    buf[16..18].copy_from_slice(&planes.to_le_bytes());
    buf[18..20].copy_from_slice(&bpp.to_le_bytes());
    buf[20..24].copy_from_slice(&bits.to_le_bytes());
    crate::guest::write_bytes(&mut ctx.memory, addr, &buf);
}

#[test]
fn stock_default_bitmap_identity_and_discardable() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::stock_default_bitmap_identity_and_discardable"
        ),
        || {
            let mut ctx = setup();
            let hdc = CreateCompatibleDC(&mut ctx, HDC::null());
            assert!(!hdc.is_null());
            let bm0 = CreateCompatibleBitmap(&mut ctx, hdc, 0, 0);
            let bm4 = CreateBitmap(&mut ctx, 0, 1, 0, 0, 0);
            let bm5 = CreateDiscardableBitmap(&mut ctx, hdc, 0, 0);
            let cur = GetCurrentObject(&mut ctx, hdc, OBJ_BITMAP);
            let real = CreateBitmap(&mut ctx, 1, 1, 1, 1, 0);
            let old = SelectObject(&mut ctx, hdc, real);
            assert_eq!(bm0, bm4);
            assert_eq!(bm0, bm5);
            assert_eq!(bm0, cur);
            assert_eq!(bm0, old);
            assert_ne!(bm0, real);

            let discard = CreateDiscardableBitmap(&mut ctx, hdc, 4, 4);
            assert!(!discard.is_null());
            assert_ne!(discard, bm0);

            SelectObject(&mut ctx, hdc, old);
            DeleteObject(&mut ctx, real);
            DeleteObject(&mut ctx, discard);
            DeleteDC(&mut ctx, hdc);
        },
    );
}

#[test]
fn create_bitmap_indirect_depths_and_validation() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::create_bitmap_indirect_depths_and_validation"
        ),
        || {
            let mut ctx = setup();
            let bm_addr = 0x2000u32;
            let out_addr = 0x2100u32;

            // NULL pointer -> ERROR_INVALID_PARAMETER.
            kernel32::set_last_error(0xdead_beef);
            assert!(CreateBitmapIndirect(&mut ctx, 0).is_null());
            assert_eq!(kernel32::last_error(), 87);

            // Non-zero bmType -> ERROR_INVALID_PARAMETER.
            write_bitmap_struct(&mut ctx, bm_addr, 1, 4, 4, 4, 1, 32, 0);
            kernel32::set_last_error(0xdead_beef);
            assert!(CreateBitmapIndirect(&mut ctx, bm_addr).is_null());
            assert_eq!(kernel32::last_error(), 87);

            // Bogus bmWidthBytes (28) is ignored, and depths round up to 1/4/8/16/24/32.
            for bpp in 1u16..=33 {
                write_bitmap_struct(&mut ctx, bm_addr, 0, 1, 1, 28, 1, bpp, 0);
                kernel32::set_last_error(0xdead_beef);
                let h = CreateBitmapIndirect(&mut ctx, bm_addr);
                if bpp > 32 {
                    assert!(h.is_null());
                    assert_eq!(kernel32::last_error(), 87);
                    continue;
                }
                assert!(!h.is_null(), "bpp={bpp}");
                let ret = GetObjectW(&mut ctx, h, 24, out_addr);
                assert_eq!(ret, 24);
                let got_width_bytes = ctx.memory.read::<u32>(out_addr + 12);
                let got_bpp = ctx.memory.read::<u16>(out_addr + 18);
                let expect = match bpp {
                    1 => 1,
                    2..=4 => 4,
                    5..=8 => 8,
                    9..=16 => 16,
                    17..=24 => 24,
                    _ => 32,
                };
                assert_eq!(got_bpp, expect, "bpp={bpp}");
                if bpp == 1 {
                    assert_eq!(got_width_bytes, 2);
                }
                DeleteObject(&mut ctx, h);
            }

            // Initial bmBits are copied into the bitmap.
            let bits_addr = 0x2200u32;
            crate::guest::write_bytes(&mut ctx.memory, bits_addr, &[0x11, 0x22, 0x33, 0x44]);
            write_bitmap_struct(&mut ctx, bm_addr, 0, 1, 1, 4, 1, 32, bits_addr);
            let h = CreateBitmapIndirect(&mut ctx, bm_addr);
            assert!(!h.is_null());
            let read_addr = 0x2300u32;
            let copied = gdi32::GetBitmapBits(&mut ctx, h, 4, read_addr);
            assert_eq!(copied, 4);
            assert_eq!(
                crate::guest::bytes(&ctx.memory, read_addr, 4).unwrap(),
                &[0x11, 0x22, 0x33, 0x44]
            );
            DeleteObject(&mut ctx, h);
        },
    );
}

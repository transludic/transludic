// SPDX-License-Identifier: Apache-2.0
//! Tests for LoadImageA V5 32-bit BI_BITFIELDS alpha preservation (AA2).

use crate::{
    Ptr, gdi32,
    handle::HANDLE,
    kernel32,
    test_util::{context_with, in_own_process},
};

fn setup_loader_ctx() -> runtime::Context {
    let ctx = context_with(0x40_0000);
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x10_0000);
    kernel32::mappings().set_limit(0x40_0000);
    ctx
}

fn install_bitmap_rsrc(ctx: &mut runtime::Context, dib_bytes: &[u8]) {
    let rsrc_at = 0x2_0000u32;
    let data_at = 0x2_1000u32;
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        data_at,
        dib_bytes
    ));
    let mut v = Vec::new();
    let dir = |v: &mut Vec<u8>, name: u32, off: u32| {
        v.extend_from_slice(&[0; 12]);
        v.extend_from_slice(&0u16.to_le_bytes());
        v.extend_from_slice(&1u16.to_le_bytes());
        v.extend_from_slice(&name.to_le_bytes());
        v.extend_from_slice(&off.to_le_bytes());
    };
    dir(&mut v, 2, 0x8000_0018); // RT_BITMAP
    dir(&mut v, 101, 0x8000_0030); // resource id 101
    dir(&mut v, 0x409, 0x48);
    for x in [data_at, dib_bytes.len() as u32, 0, 0] {
        v.extend_from_slice(&x.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, rsrc_at, &v));
    kernel32::lock().resources = rsrc_at..rsrc_at + v.len() as u32;
}

fn make_dst_dib(ctx: &mut runtime::Context, w: i32, h: i32) -> (gdi32::HDC, gdi32::HBITMAP, u32) {
    let dst_dc = gdi32::CreateCompatibleDC(ctx, HANDLE::null());
    let mut dst_bi = Vec::new();
    for v in [40u32, w as u32, (-h) as u32] {
        dst_bi.extend_from_slice(&v.to_le_bytes());
    }
    dst_bi.extend_from_slice(&1u16.to_le_bytes());
    dst_bi.extend_from_slice(&32u16.to_le_bytes());
    dst_bi.extend_from_slice(&[0; 24]);
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        0x3_0000,
        &dst_bi
    ));
    let dst_dib =
        gdi32::CreateDIBSection(ctx, dst_dc, Ptr::new(0x3_0000), 0, Ptr::new(0x3_0100), 0, 0);
    assert!(!dst_dib.is_null());
    gdi32::SelectObject(ctx, dst_dc, dst_dib);
    let dst_bits = ctx.memory.read::<u32>(0x3_0100);
    assert_ne!(dst_bits, 0);
    (dst_dc, dst_dib, dst_bits)
}

/// AA2: Loading a V5 32-bit BI_BITFIELDS (0x00ff0000/0x0000ff00/0x000000ff) bitmap preserves
/// its alpha channel for both GetDIBits and GdiAlphaBlend (Wine: dibdrv/dc.c init_dib_info,
/// primitives.c convert_to_8888).
#[test]
fn load_v5_32bpp_bitfields_preserves_alpha() {
    in_own_process(
        concat!(module_path!(), "::load_v5_32bpp_bitfields_preserves_alpha"),
        || {
            let mut ctx = setup_loader_ctx();
            let ctx = &mut ctx;
            let (dst_dc, dst_dib, dst_bits) = make_dst_dib(ctx, 2, 1);

            // BITMAPV5HEADER (124 bytes), 2x1 top-down, 32bpp, BI_BITFIELDS (3),
            // masks 0x00ff0000 / 0x0000ff00 / 0x000000ff / alpha 0xff000000.
            let mut v5 = Vec::with_capacity(132);
            v5.extend_from_slice(&124u32.to_le_bytes());
            v5.extend_from_slice(&2i32.to_le_bytes());
            v5.extend_from_slice(&(-1i32).to_le_bytes());
            v5.extend_from_slice(&1u16.to_le_bytes());
            v5.extend_from_slice(&32u16.to_le_bytes());
            v5.extend_from_slice(&3u32.to_le_bytes()); // BI_BITFIELDS
            v5.extend_from_slice(&[0u8; 20]); // biSizeImage..biClrImportant
            v5.extend_from_slice(&0x00ff_0000u32.to_le_bytes());
            v5.extend_from_slice(&0x0000_ff00u32.to_le_bytes());
            v5.extend_from_slice(&0x0000_00ffu32.to_le_bytes());
            v5.extend_from_slice(&0xff00_0000u32.to_le_bytes());
            v5.extend_from_slice(&[0u8; 124 - 56]);
            // Premultiplied pixels:
            // px0: alpha=0x80, R=0x80, G=0, B=0 -> 0x80800000
            // px1: alpha=0xff, R=0, G=0xff, B=0 -> 0xff00ff00
            v5.extend_from_slice(&0x8080_0000u32.to_le_bytes());
            v5.extend_from_slice(&0xff00_ff00u32.to_le_bytes());
            install_bitmap_rsrc(ctx, &v5);

            let hbm = crate::user32::LoadImageA(ctx, 0, Ptr::new(101), 0, 0, 0, 0);
            assert!(!hbm.is_null());

            // 1) Read back via GetDIBits: both alpha bytes must match exactly.
            let bmi_addr = 0x3_0400u32;
            let bits_out = 0x3_0500u32;
            let mut bi = Vec::with_capacity(40);
            bi.extend_from_slice(&40u32.to_le_bytes());
            bi.extend_from_slice(&2i32.to_le_bytes());
            bi.extend_from_slice(&(-1i32).to_le_bytes());
            bi.extend_from_slice(&1u16.to_le_bytes());
            bi.extend_from_slice(&32u16.to_le_bytes());
            bi.extend_from_slice(&[0u8; 24]);
            assert!(crate::guest::write_bytes(&mut ctx.memory, bmi_addr, &bi));
            assert_eq!(
                gdi32::GetDIBits(ctx, dst_dc, hbm, 0, 1, bits_out, bmi_addr, 0),
                1
            );
            assert_eq!(ctx.memory.read::<u32>(bits_out), 0x8080_0000);
            assert_eq!(ctx.memory.read::<u32>(bits_out + 4), 0xff00_ff00);

            // 2) Draw via GdiAlphaBlend (AC_SRC_OVER=0, SourceConstantAlpha=0xff, AC_SRC_ALPHA=1)
            // onto a blue destination (0xff0000ff):
            // - px0 (a=0x80, premul R=0x80): out_B = 0xff*(255-128)/255 = 127 (0x7f), out_R = 0x80
            // - px1 (a=0xff, premul G=0xff): out = 0xff00ff00 (pure green, blue replaced!)
            assert!(crate::guest::write_bytes(
                &mut ctx.memory,
                dst_bits,
                &[0xff, 0x00, 0x00, 0xff, 0xff, 0x00, 0x00, 0xff]
            ));
            let src_dc = gdi32::CreateCompatibleDC(ctx, HANDLE::null());
            let prev = gdi32::SelectObject(ctx, src_dc, hbm);
            assert!(!prev.is_null());
            let blend_fn = 0x01ff_0000u32; // AC_SRC_OVER | (0xff << 16) | (AC_SRC_ALPHA << 24)
            assert!(gdi32::GdiAlphaBlend(
                ctx, dst_dc, 0, 0, 2, 1, src_dc, 0, 0, 2, 1, blend_fn
            ));
            let out0 = ctx.memory.read::<u32>(dst_bits);
            let out1 = ctx.memory.read::<u32>(dst_bits + 4);
            assert_eq!((out0 >> 16) & 0xff, 0x80, "px0 red={out0:#x}");
            assert!(
                (out0 & 0xff) >= 0x7e && (out0 & 0xff) <= 0x80,
                "px0 blended blue={out0:#x} (alpha was stripped if 0xff)"
            );
            assert_eq!(out1 & 0x00ff_ffff, 0x0000_ff00, "px1 green={out1:#x}");

            gdi32::SelectObject(ctx, src_dc, prev);
            gdi32::DeleteObject(ctx, hbm);
            gdi32::DeleteDC(ctx, src_dc);
            gdi32::DeleteDC(ctx, dst_dc);
            gdi32::DeleteObject(ctx, dst_dib);
        },
    );
}

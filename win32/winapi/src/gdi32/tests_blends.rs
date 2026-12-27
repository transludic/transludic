// SPDX-License-Identifier: Apache-2.0
//! Tests for GdiTransparentBlt, GdiAlphaBlend, and GdiGradientFill.

use runtime::Context;

use crate::{
    gdi32::{self, Bitmap, GdiAlphaBlend, GdiGradientFill, GdiTransparentBlt, HDC},
    kernel32,
};

fn dib_dc(ctx: &mut Context, at: u32, w: u32, h: u32, fill: u32) -> HDC {
    let bytes: Vec<u8> = (0..(w * h)).flat_map(|_| fill.to_le_bytes()).collect();
    crate::guest::write_bytes(&mut ctx.memory, at, &bytes);
    let mut bmp = Bitmap::new_simple(w, h, at);
    bmp.bgrx = true;
    bmp.dib = true;
    gdi32::lock().new_memory_dc(bmp)
}

fn write_trivertex(ctx: &mut Context, addr: u32, x: i32, y: i32, r: u16, g: u16, b: u16, a: u16) {
    let mut buf = Vec::with_capacity(16);
    for v in [x, y] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    for v in [r, g, b, a] {
        buf.extend_from_slice(&v.to_le_bytes());
    }
    crate::guest::write_bytes(&mut ctx.memory, addr, &buf);
}

#[test]
fn gdi_transparent_blt_and_alpha_blend() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::gdi_transparent_blt_and_alpha_blend"),
        || {
            let mut ctx = crate::test_util::context();
            let dst = dib_dc(&mut ctx, 0x2000, 1, 1, 0x0012_3456);
            let src = dib_dc(&mut ctx, 0x3000, 1, 1, 0xffff_ffff);
            // Wine bitmap.c:6376: alpha byte ignored when comparing against RGB(255,255,255).
            assert!(GdiTransparentBlt(
                &mut ctx,
                dst,
                0,
                0,
                1,
                1,
                src,
                0,
                0,
                1,
                1,
                0x00ff_ffff
            ));
            assert_eq!(ctx.memory.read::<u32>(0x2000), 0x0012_3456);

            // AlphaBlend constant alpha = 0xff overwrites destination.
            let ftn = 0x00ff_0000u32; // AC_SRC_OVER, constant alpha 255
            assert!(GdiAlphaBlend(
                &mut ctx, dst, 0, 0, 1, 1, src, 0, 0, 1, 1, ftn
            ));
            assert_eq!(ctx.memory.read::<u32>(0x2000), 0xffff_ffff);
        },
    );
}

#[test]
fn gdi_gradient_fill_rect_and_triangle() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::gdi_gradient_fill_rect_and_triangle"),
        || {
            let mut ctx = crate::test_util::context();
            let dst = dib_dc(&mut ctx, 0x4000, 4, 4, 0);
            let verts = 0x5000u32;
            let mesh = 0x5100u32;

            // Validation failures (Wine: dlls/gdi32/tests/bitmap.c test_GdiGradientFill).
            kernel32::set_last_error(0xdead_beef);
            assert!(!GdiGradientFill(&mut ctx, dst, 0, 2, mesh, 1, 0));
            assert_eq!(kernel32::last_error(), 87);
            kernel32::set_last_error(0xdead_beef);
            assert!(!GdiGradientFill(&mut ctx, dst, verts, 2, mesh, 1, 99));
            assert_eq!(kernel32::last_error(), 87);
            // Unknown DC sets ERROR_INVALID_PARAMETER (87).
            kernel32::set_last_error(0xdead_beef);
            assert!(!GdiGradientFill(
                &mut ctx,
                HDC::from_raw(0xdead),
                verts,
                2,
                mesh,
                1,
                0
            ));
            assert_eq!(kernel32::last_error(), 87);

            // Horizontal gradient from (0,0,0,a=0x4000) to (0xff00,0xff00,0xff00,a=0xc000)
            // across x = 0..4; 32-bit DIB receives interpolated Alpha in byte 3 (Wine:
            // primitives.c gradient_rgb_8888).
            write_trivertex(&mut ctx, verts, 0, 0, 0, 0, 0, 0x4000);
            write_trivertex(&mut ctx, verts + 16, 4, 4, 0xff00, 0xff00, 0xff00, 0xc000);
            crate::guest::write_bytes(&mut ctx.memory, mesh, &[0, 0, 0, 0, 1, 0, 0, 0]);
            assert!(GdiGradientFill(&mut ctx, dst, verts, 2, mesh, 1, 0));
            let p0 = ctx.memory.read::<u32>(0x4000);
            let p2 = ctx.memory.read::<u32>(0x4008);
            let p3 = ctx.memory.read::<u32>(0x400c);
            assert_eq!(p0, 0x4000_0000);
            assert!((p2 & 0xff) > 100 && (p2 & 0xff) < 160, "mid={p2:#x}");
            assert_eq!(p2 >> 24, 0x80, "mid alpha={p2:#x}");
            assert!((p3 & 0xff) > 170, "right={p3:#x}");
            assert_eq!(p3 >> 24, 0xa0, "right alpha={p3:#x}");

            // Out-of-range mesh index fails and leaves LastError untouched (Wine:
            // test_GdiGradientFill).
            kernel32::set_last_error(0xdead_beef);
            crate::guest::write_bytes(&mut ctx.memory, mesh, &[0, 0, 0, 0, 5, 0, 0, 0]);
            assert!(!GdiGradientFill(&mut ctx, dst, verts, 2, mesh, 1, 0));
            assert_eq!(kernel32::last_error(), 0xdead_beef);

            // Triangle gradient: red (a=0x8000) at (0,0), green (a=0x8000) at (4,0),
            // blue (a=0xff00) at (0,4).
            let tri_dst = dib_dc(&mut ctx, 0x6000, 4, 4, 0);
            write_trivertex(&mut ctx, verts, 0, 0, 0xff00, 0, 0, 0x8000);
            write_trivertex(&mut ctx, verts + 16, 4, 0, 0, 0xff00, 0, 0x8000);
            write_trivertex(&mut ctx, verts + 32, 0, 4, 0, 0, 0xff00, 0xff00);
            let tri_mesh: [u32; 3] = [0, 1, 2];
            let tri_bytes: Vec<u8> = tri_mesh.iter().flat_map(|v| v.to_le_bytes()).collect();
            crate::guest::write_bytes(&mut ctx.memory, mesh, &tri_bytes);
            assert!(GdiGradientFill(&mut ctx, tri_dst, verts, 3, mesh, 1, 2));
            // Pixel (0, 0) is on top & left edges -> pure red with alpha 0x80 (0x80ff0000).
            assert_eq!(ctx.memory.read::<u32>(0x6000), 0x80ff_0000);
            // Pixel (2, 2) lies on the right-side diagonal edge -> excluded by top-left rule.
            assert_eq!(ctx.memory.read::<u32>(0x6000 + (2 * 4 + 2) * 4), 0);
            // Pixel (3, 3) is outside the triangle, stays 0.
            assert_eq!(ctx.memory.read::<u32>(0x6000 + (3 * 4 + 3) * 4), 0);
        },
    );
}

#[test]
fn gdi_gradient_fill_32bpp_bitfields_alpha_and_masks() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::gdi_gradient_fill_32bpp_bitfields_alpha_and_masks"
        ),
        || {
            let mut ctx = crate::test_util::context();
            let verts = 0x5000u32;
            let mesh = 0x5100u32;

            // 1) 32bpp BI_BITFIELDS with standard masks 0x00ff0000 / 0x0000ff00 / 0x000000ff:
            // Wine dibdrv/bitblt.c:1459,1471,1483 clears Alpha to 0 (Windows bug).
            crate::guest::write_bytes(&mut ctx.memory, 0x2000, &[0; 64]);
            let mut bf_std = Bitmap::new_simple(4, 4, 0x2000);
            bf_std.bgrx = true;
            bf_std.dib = true;
            bf_std.bitfields = true;
            bf_std.masks = [0x00ff_0000, 0x0000_ff00, 0x0000_00ff];
            let dc_std = gdi32::lock().new_memory_dc(bf_std);

            write_trivertex(&mut ctx, verts, 0, 0, 0xff00, 0, 0, 0x8000);
            write_trivertex(&mut ctx, verts + 16, 4, 4, 0xff00, 0, 0, 0xff00);
            crate::guest::write_bytes(&mut ctx.memory, mesh, &[0, 0, 0, 0, 1, 0, 0, 0]);
            assert!(GdiGradientFill(&mut ctx, dc_std, verts, 2, mesh, 1, 0));
            assert_eq!(
                ctx.memory.read::<u32>(0x2000),
                0x00ff_0000,
                "32bpp BI_BITFIELDS rect gradient must write alpha=0"
            );

            // Triangle mode on BI_BITFIELDS also writes alpha=0.
            crate::guest::write_bytes(&mut ctx.memory, 0x2000, &[0; 64]);
            write_trivertex(&mut ctx, verts, 0, 0, 0, 0xff00, 0, 0xff00);
            write_trivertex(&mut ctx, verts + 16, 4, 0, 0, 0xff00, 0, 0xff00);
            write_trivertex(&mut ctx, verts + 32, 0, 4, 0, 0xff00, 0, 0xff00);
            let tri_bytes: Vec<u8> = [0u32, 1, 2].iter().flat_map(|v| v.to_le_bytes()).collect();
            crate::guest::write_bytes(&mut ctx.memory, mesh, &tri_bytes);
            assert!(GdiGradientFill(&mut ctx, dc_std, verts, 3, mesh, 1, 2));
            assert_eq!(
                ctx.memory.read::<u32>(0x2000),
                0x0000_ff00,
                "32bpp BI_BITFIELDS triangle gradient must write alpha=0"
            );

            // 2) 32bpp BI_BITFIELDS with swapped masks R=0xff, G=0xff00, B=0xff0000:
            // red writes into the low byte, blue into byte 2, and alpha stays 0.
            crate::guest::write_bytes(&mut ctx.memory, 0x3000, &[0; 64]);
            let mut bf_swap = Bitmap::new_simple(4, 4, 0x3000);
            bf_swap.bgrx = true;
            bf_swap.dib = true;
            bf_swap.bitfields = true;
            bf_swap.masks = [0x0000_00ff, 0x0000_ff00, 0x00ff_0000];
            let dc_swap = gdi32::lock().new_memory_dc(bf_swap);

            write_trivertex(&mut ctx, verts, 0, 0, 0xff00, 0, 0, 0xff00);
            write_trivertex(&mut ctx, verts + 16, 4, 4, 0, 0, 0xff00, 0xff00);
            crate::guest::write_bytes(&mut ctx.memory, mesh, &[0, 0, 0, 0, 1, 0, 0, 0]);
            assert!(GdiGradientFill(&mut ctx, dc_swap, verts, 2, mesh, 1, 0));
            assert_eq!(
                ctx.memory.read::<u32>(0x3000),
                0x0000_00ff,
                "swapped BI_BITFIELDS left edge red in low byte with alpha=0"
            );
            let right = ctx.memory.read::<u32>(0x300c);
            assert_eq!(right >> 24, 0, "swapped BI_BITFIELDS alpha=0");
            assert!(
                ((right >> 16) & 0xff) > 170,
                "swapped BI_BITFIELDS blue in byte 2: {right:#x}"
            );
        },
    );
}

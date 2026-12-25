//! Review fixes: 2x1 YUV/RGBG sub_rect and d3d8::CopyRects, non-multiple-of-4 DXT partial upload
//! clamping, WGSL def cN overlay bounds, D3DFMT_D32_LOCKABLE block dim, and d3d6 priority/LOD.

use super::*;
use crate::test_util::{context_with, in_own_process};

const YUY2: u32 = u32::from_le_bytes(*b"YUY2");
const D3DFMT_D32_LOCKABLE: u32 = 84;

#[test]
fn sub_rect_2x1_yuv_and_non_mult4_dxt_clamping() {
    // Blocker 1: YUY2 is 2x1 = 4 bytes per block; Y coordinates must use block height 1, not 2.
    let (pitch, _) = image_size(YUY2, 8, 4);
    assert_eq!(pitch, 16);
    let sub = wgpu::sub_rect(YUY2, (8, 4), pitch, [2, 1, 6, 3], false).unwrap();
    assert_eq!(sub.region, [2, 1, 4, 2]);
    assert_eq!(sub.offset, 16 + 4);
    assert_eq!(sub.len, 16 + 8);
    assert_eq!(sub.rows, 2);

    let sub_blk = wgpu::sub_rect(YUY2, (8, 4), pitch, [2, 1, 6, 3], true).unwrap();
    assert_eq!(sub_blk.region, [2, 1, 4, 2]);
    assert_eq!(sub_blk.offset, 20);
    assert_eq!(sub_blk.rows, 2);

    // Blocker 3: 6x6 DXT1 mip level with partial dirty rect [4, 0, 6, 4]:
    // sub_rect rounds sw up to 4, so GL must clamp sw to (6 - 4) = 2 before TexSubImage.
    let (dpitch, _) = image_size(D3DFMT_DXT1, 6, 6);
    assert_eq!(dpitch, 16);
    let dsub = wgpu::sub_rect(D3DFMT_DXT1, (6, 6), dpitch, [4, 0, 6, 4], true).unwrap();
    assert_eq!(dsub.region, [4, 0, 4, 4]);
    let [x, y, sw, sh] = dsub.region;
    let clamped_w = sw.min(6u32.saturating_sub(x));
    let clamped_h = sh.min(6u32.saturating_sub(y));
    assert_eq!((clamped_w, clamped_h), (2, 4));
    assert!(x + clamped_w <= 6 && y + clamped_h <= 6);
    let dxt_fmt = format::gl_format_s3tc(D3DFMT_DXT1).unwrap();
    let src = [0xabu8; 8];
    let packed = format::convert(
        &dxt_fmt,
        &src,
        dpitch as usize,
        clamped_w,
        clamped_h,
        &[[0; 4]; 256],
    );
    assert_eq!(packed, src);

    // Nit: D3DFMT_D32_LOCKABLE (84) is 4 bytes per pixel.
    assert_eq!(format_block_dim(D3DFMT_D32_LOCKABLE), (1, 1, 4));
}

#[test]
fn d3d8_copy_rects_yuy2_preserves_y_coordinates() {
    in_own_process(
        concat!(
            module_path!(),
            "::d3d8_copy_rects_yuy2_preserves_y_coordinates"
        ),
        || {
            let mut ctx = context_with(0x10_0000);
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::Heap::new(0x2_0000, 0xc_0000);
            let ret = crate::test_util::RET;
            unsafe {
                crate::d3d8::IDirect3D8::VTABLE = ret;
                crate::d3d8::IDirect3DDevice8::VTABLE = ret;
                crate::d3d8::IDirect3DSurface8::VTABLE = ret;
                crate::d3d8::IDirect3DSwapChain8::VTABLE = ret;
                IDirect3D9::VTABLE = ret;
                IDirect3DDevice9::VTABLE = ret;
                IDirect3DSurface9::VTABLE = ret;
                IDirect3DSwapChain9::VTABLE = ret;
            }
            const PP: u32 = 0x2000;
            const OUT: u32 = 0x3000;
            const LOCKED: u32 = 0x3020;
            const RECT: u32 = 0x3040;
            const PT: u32 = 0x3060;

            let d3d8 = crate::d3d8::Direct3DCreate8(ctx, 220);
            // D3D8 D3DPRESENT_PARAMETERS (13 dwords): SwapEffect at [5], Windowed at [7].
            let mut pp = [0u32; 13];
            (pp[0], pp[1], pp[2], pp[3], pp[5], pp[7]) = (64, 64, D3DFMT_X8R8G8B8, 1, 1, 1);
            ctx.memory.write(PP, pp);
            assert_eq!(
                crate::d3d8::IDirect3D8::CreateDevice(ctx, d3d8, 0, 1, 0x100, 0x40, PP, OUT),
                S_OK
            );
            let dev = ctx.memory.read::<u32>(OUT);

            assert_eq!(
                IDirect3DDevice9::CreateOffscreenPlainSurface(
                    ctx,
                    dev,
                    8,
                    4,
                    YUY2,
                    D3DPOOL_SCRATCH,
                    OUT,
                    0
                ),
                S_OK
            );
            let src = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::CreateOffscreenPlainSurface(
                    ctx,
                    dev,
                    8,
                    4,
                    YUY2,
                    D3DPOOL_SCRATCH,
                    OUT,
                    0
                ),
                S_OK
            );
            let dst = ctx.memory.read::<u32>(OUT);

            // Fill each row y with distinct marker 0x1000 * (y + 1) + col.
            assert_eq!(
                crate::d3d8::IDirect3DSurface8::LockRect(ctx, src, LOCKED, 0, 0),
                S_OK
            );
            let [sp, sbits]: [u32; 2] = ctx.memory.read(LOCKED);
            assert_eq!(sp, 16);
            for y in 0..4u32 {
                for bx in 0..4u32 {
                    ctx.memory
                        .write::<u32>(sbits + y * sp + bx * 4, 0x1000 * (y + 1) + bx);
                }
            }
            assert_eq!(crate::d3d8::IDirect3DSurface8::UnlockRect(ctx, src), S_OK);

            // Blocker 2: Copy rect [2, 1, 6, 3] (2x1 blocks: bx=1..3, y=1..3) to (2, 1).
            ctx.memory.write::<[u32; 4]>(RECT, [2, 1, 6, 3]);
            ctx.memory.write::<[u32; 2]>(PT, [2, 1]);
            assert_eq!(
                crate::d3d8::IDirect3DDevice8::CopyRects(ctx, dev, src, RECT, 1, dst, PT),
                S_OK
            );

            assert_eq!(
                crate::d3d8::IDirect3DSurface8::LockRect(ctx, dst, LOCKED, 0, 0x10),
                S_OK
            );
            let [dp, dbits]: [u32; 2] = ctx.memory.read(LOCKED);
            assert_eq!(dp, 16);
            // Row 0 must remain 0; rows 1 and 2 must hold markers for bx=1 and bx=2.
            assert_eq!(ctx.memory.read::<u32>(dbits + 4), 0);
            assert_eq!(ctx.memory.read::<u32>(dbits + dp + 4), 0x2001);
            assert_eq!(ctx.memory.read::<u32>(dbits + dp + 8), 0x2002);
            assert_eq!(ctx.memory.read::<u32>(dbits + 2 * dp + 4), 0x3001);
            assert_eq!(ctx.memory.read::<u32>(dbits + 2 * dp + 8), 0x3002);
            assert_eq!(ctx.memory.read::<u32>(dbits + 3 * dp + 4), 0);
            assert_eq!(crate::d3d8::IDirect3DSurface8::UnlockRect(ctx, dst), S_OK);
        },
    );
}

#[test]
fn wgsl_def_overlay_does_not_overwrite_ints_or_bools() {
    // Blocker 4: a shader with def cN where N >= l.consts must not clobber adjacent ints/bools.
    // Build a ps_2_0 shader that defines c5 (unused) and moves c0 to oC0 (so l.consts <= 1).
    let words: [u32; 15] = [
        0xffff_0200, // ps_2_0
        0x0500_0051, // def
        0xa00f_0005, // c5
        0x3f80_0000,
        0x3f80_0000,
        0x3f80_0000,
        0x3f80_0000,
        0x0200_0001, // mov
        0x800f_0800, // oC0
        0xa0e4_0000, // c0
        0x0000_ffff, // end
        0,
        0,
        0,
        0,
    ];
    let sh = shader::parse(&words[..11]).unwrap();
    let tr = wgsl::pixel(&sh, glsl::PsKey::default()).unwrap();
    // Verify wgpu::overlay_defs writes in-range defs and never overwrites adjacent ints/bools.
    let n = (tr.layout.consts as usize).min(224);
    let base = tr.layout.c as usize;
    let ints_at = base + n;
    let mut block = vec![[0u32; 4]; ints_at + 17];
    block[ints_at] = [0xdead_beef; 4];
    let defs_with_oob = [(0u16, [1, 2, 3, 4]), (n as u16, [0xbaad_f00d; 4])];
    wgpu::overlay_defs(&mut block, base, n, &defs_with_oob);
    if n > 0 {
        assert_eq!(block[base], [1, 2, 3, 4]);
    }
    assert_eq!(block[ints_at], [0xdead_beef; 4]);
    // Also run with the shader's parsed defs directly.
    wgpu::overlay_defs(&mut block, base, n, &tr.defs);
    assert_eq!(block[ints_at], [0xdead_beef; 4]);
}

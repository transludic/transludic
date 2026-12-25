//! Vertex declaration offset alignment, shader version/type/constant bounds, and
//! DrawPrimitive* with NULL vertex declaration or index buffer (Wine: d3d9/tests/device.c).

use super::*;
use crate::test_util::{context_with, in_own_process};

const A: u32 = 0x2000;
const OUT: u32 = 0x3000;
const OUT2: u32 = 0x3004;
const OUT3: u32 = 0x3008;
const CODE: u32 = 0x4000;

fn setup() -> (Context, u32, u32) {
    let mut ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::Heap::new(0x2_0000, 0xc_0000);
    let ret = crate::test_util::RET;
    unsafe {
        IDirect3D9::VTABLE = ret;
        IDirect3DDevice9::VTABLE = ret;
        IDirect3DSurface9::VTABLE = ret;
        IDirect3DSwapChain9::VTABLE = ret;
        IDirect3DVertexDeclaration9::VTABLE = ret;
        IDirect3DVertexShader9::VTABLE = ret;
        IDirect3DPixelShader9::VTABLE = ret;
        IDirect3DVertexBuffer9::VTABLE = ret;
        IDirect3DIndexBuffer9::VTABLE = ret;
    }
    let host = crate::user32::create_host_window("t", 64, 64).to_raw();
    let d3d = Direct3DCreate9(&mut ctx, 32);
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8]) = (64, 64, D3DFMT_X8R8G8B8, 1, 1, 1);
    ctx.memory.write(A, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(&mut ctx, d3d, 0, 1, host, 0x40, A, OUT),
        S_OK
    );
    let dev = ctx.memory.read::<u32>(OUT);
    (ctx, d3d, dev)
}

#[test]
fn vdecl_alignment_shader_bounds_and_null_vdecl_draws() {
    in_own_process(
        concat!(
            module_path!(),
            "::vdecl_alignment_shader_bounds_and_null_vdecl_draws"
        ),
        || {
            let (mut ctx, d3d, dev) = setup();
            let ctx = &mut ctx;

            // 1. Vertex declaration offset must be DWORD aligned (E_FAIL otherwise).
            const E_FAIL: u32 = 0x8000_4005;
            for (off, want) in [
                (16u16, S_OK),
                (17, E_FAIL),
                (18, E_FAIL),
                (19, E_FAIL),
                (20, S_OK),
            ] {
                let decl: [[u8; 8]; 3] = [
                    [0, 0, 0, 0, 2, 0, 0, 0], // stream 0, offset 0, FLOAT3, POSITION
                    [0, 0, off as u8, (off >> 8) as u8, 4, 0, 10, 0], // D3DCOLOR, COLOR
                    [0xff, 0, 0, 0, 17, 0, 0, 0], // D3DDECL_END
                ];
                ctx.memory.write(A, decl);
                assert_eq!(
                    IDirect3DDevice9::CreateVertexDeclaration(ctx, dev, A, OUT),
                    want,
                    "offset {off}"
                );
                if want == S_OK {
                    let d = ctx.memory.read::<u32>(OUT);
                    assert_eq!(IDirect3DVertexDeclaration9::Release(ctx, d), 0);
                }
            }

            // 2. Shader type, version, and constant register bounds.
            let write_words = |ctx: &mut Context, words: &[u32]| {
                for (i, &w) in words.iter().enumerate() {
                    ctx.memory.write::<u32>(CODE + 4 * i as u32, w);
                }
            };
            let simple_ps = [
                0xffff_0101u32,
                0x0000_0001,
                0x800f_0000,
                0x90e4_0000,
                0x0000_ffff,
            ];
            let simple_vs = [
                0xfffe_0101u32,
                0x0000_0001,
                0xc00f_0000,
                0x90e4_0000,
                0x0000_ffff,
            ];
            let ps_4_0 = [0xffff_0400u32, 0x0000_ffff];
            let vs_1_255 = [
                0xfffe_0101u32,
                0x0000_0001,
                0xc00f_0000,
                0xa0e4_00ff,
                0x0000_ffff,
            ];
            let vs_1_256 = [
                0xfffe_0101u32,
                0x0000_0001,
                0xc00f_0000,
                0xa0e4_0100,
                0x0000_ffff,
            ];
            let vs_3_i16 = [
                0xfffe_0300u32,
                0x0500_0030,
                0xf00f_0010,
                1,
                1,
                1,
                1,
                0x0000_ffff,
            ];
            let vs_3_b16 = [0xfffe_0300u32, 0x0200_002f, 0xe00f_0810, 1, 0x0000_ffff];
            let ps_1_8 = [
                0xffff_0101u32,
                0x0000_0051,
                0xa00f_0008,
                0x3f80_0000,
                0x3f80_0000,
                0x3f80_0000,
                0x3f80_0000,
                0x0000_ffff,
            ];
            let ps_2_32 = [
                0xffff_0200u32,
                0x0500_0051,
                0xa00f_0020,
                0x3f80_0000,
                0x3f80_0000,
                0x3f80_0000,
                0x3f80_0000,
                0x0000_ffff,
            ];
            let ps_3_224 = [
                0xffff_0300u32,
                0x0500_0051,
                0xa00f_00e0,
                0x3f80_0000,
                0x3f80_0000,
                0x3f80_0000,
                0x3f80_0000,
                0x0000_ffff,
            ];
            let ps_2_0_boolint = [0xffff_0200u32, 0x0200_002f, 0xe00f_0800, 1, 0x0000_ffff];

            write_words(ctx, &simple_ps);
            assert_eq!(
                IDirect3DDevice9::CreateVertexShader(ctx, dev, CODE, OUT),
                D3DERR_INVALIDCALL
            );
            write_words(ctx, &simple_vs);
            assert_eq!(
                IDirect3DDevice9::CreatePixelShader(ctx, dev, CODE, OUT),
                D3DERR_INVALIDCALL
            );
            write_words(ctx, &ps_4_0);
            assert_eq!(
                IDirect3DDevice9::CreatePixelShader(ctx, dev, CODE, OUT),
                D3DERR_INVALIDCALL
            );
            write_words(ctx, &vs_1_255);
            assert_eq!(
                IDirect3DDevice9::CreateVertexShader(ctx, dev, CODE, OUT),
                S_OK
            );
            let vs = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirect3DVertexShader9::Release(ctx, vs), 0);

            for bad_vs in [&vs_1_256[..], &vs_3_i16[..], &vs_3_b16[..]] {
                write_words(ctx, bad_vs);
                assert_eq!(
                    IDirect3DDevice9::CreateVertexShader(ctx, dev, CODE, OUT),
                    D3DERR_INVALIDCALL
                );
            }
            // Mixed / software vertex processing allows up to 8192 VS float constants.
            write_words(ctx, &vs_1_256);
            lock().creation[3] = 0x80; // D3DCREATE_MIXED_VERTEXPROCESSING
            assert_eq!(
                IDirect3DDevice9::CreateVertexShader(ctx, dev, CODE, OUT),
                S_OK
            );
            let vs_sw = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirect3DVertexShader9::Release(ctx, vs_sw), 0);
            lock().creation[3] = 0x40; // D3DCREATE_HARDWARE_VERTEXPROCESSING
            for bad_ps in [
                &ps_1_8[..],
                &ps_2_32[..],
                &ps_3_224[..],
                &ps_2_0_boolint[..],
            ] {
                write_words(ctx, bad_ps);
                assert_eq!(
                    IDirect3DDevice9::CreatePixelShader(ctx, dev, CODE, OUT),
                    D3DERR_INVALIDCALL
                );
            }

            // 3. Draws with NULL vertex declaration return D3DERR_INVALIDCALL; DrawPrimitiveUP
            // clears stream 0's vb while preserving stride; DrawIndexedPrimitiveUP also clears ib.
            assert_eq!(
                IDirect3DDevice9::CreateVertexBuffer(ctx, dev, 64, 0, 0, D3DPOOL_DEFAULT, OUT, 0),
                S_OK
            );
            let vb = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::CreateIndexBuffer(ctx, dev, 64, 0, 101, D3DPOOL_DEFAULT, OUT, 0),
                S_OK
            );
            let ib = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::SetStreamSource(ctx, dev, 0, vb, 0, 16),
                S_OK
            );
            assert_eq!(IDirect3DDevice9::SetVertexDeclaration(ctx, dev, 0), S_OK);

            assert_eq!(
                IDirect3DDevice9::DrawPrimitive(ctx, dev, 4, 0, 2),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::GetStreamSource(ctx, dev, 0, OUT, OUT2, OUT3),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), vb);
            IDirect3DVertexBuffer9::Release(ctx, vb);

            assert_eq!(
                IDirect3DDevice9::DrawPrimitiveUP(ctx, dev, 4, 2, A, 16),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::GetStreamSource(ctx, dev, 0, OUT, OUT2, OUT3),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(ctx.memory.read::<u32>(OUT2), 0);
            assert_eq!(ctx.memory.read::<u32>(OUT3), 16);

            assert_eq!(IDirect3DDevice9::SetIndices(ctx, dev, 0), S_OK);
            assert_eq!(
                IDirect3DDevice9::DrawIndexedPrimitive(ctx, dev, 4, 0, 0, 4, 0, 2),
                D3DERR_INVALIDCALL
            );
            assert_eq!(IDirect3DDevice9::SetIndices(ctx, dev, ib), S_OK);
            assert_eq!(
                IDirect3DDevice9::DrawIndexedPrimitive(ctx, dev, 4, 0, 0, 4, 0, 2),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::DrawIndexedPrimitiveUP(ctx, dev, 4, 0, 4, 2, A, 101, A, 16),
                D3DERR_INVALIDCALL
            );
            assert_eq!(IDirect3DDevice9::GetIndices(ctx, dev, OUT), S_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);

            IDirect3DVertexBuffer9::Release(ctx, vb);
            IDirect3DIndexBuffer9::Release(ctx, ib);
            assert_eq!(IDirect3DDevice9::Release(ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(ctx, d3d), 0);
        },
    );
}

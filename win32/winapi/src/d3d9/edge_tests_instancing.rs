//! SetStreamSourceFreq (instancing).

use super::*;
use crate::test_util::{context, in_own_process};

/// SetStreamSourceFreq's rules, as wined3d's: INSTANCEDATA with INDEXEDDATA, INSTANCEDATA on
/// stream 0 and a zero divider are invalid calls; the flags and the frequency's 23 bits are
/// kept; Get returns them.
#[test]
fn stream_source_freq() {
    in_own_process(concat!(module_path!(), "::stream_source_freq"), || {
        let mut ctx = context();
        let (idx, inst) = (STREAMSOURCE_INDEXEDDATA, STREAMSOURCE_INSTANCEDATA);
        assert_eq!(stream_freq(0, idx | 40), Some(idx | 40));
        assert_eq!(stream_freq(1, inst | 1), Some(inst | 1));
        assert_eq!(stream_freq(0, inst | 1), None);
        assert_eq!(stream_freq(1, idx | inst | 1), None);
        assert_eq!(stream_freq(1, 0), None);
        assert_eq!(stream_freq(16, 1), None);
        assert_eq!(stream_freq(2, 0x1fff_ffff), Some(0x7f_ffff));
        assert_eq!(
            IDirect3DDevice9::SetStreamSourceFreq(&mut ctx, 0, 1, inst | 1),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice9::SetStreamSourceFreq(&mut ctx, 0, 0, inst | 1),
            D3DERR_INVALIDCALL
        );
        let out = 0x2000;
        assert_eq!(
            IDirect3DDevice9::GetStreamSourceFreq(&mut ctx, 0, 1, out),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(out), inst | 1);
        assert_eq!(
            IDirect3DDevice9::GetStreamSourceFreq(&mut ctx, 0, 16, out),
            D3DERR_INVALIDCALL
        );
    });
}

/// Wine's d3d9 visual.c stream_test, drawn on the GL backend (EGL surfaceless; skipped without
/// one): an indexed draw draws stream 0's frequency of instances (Wine: dlls/d3d9/device.c
/// d3d9_device_DrawIndexedPrimitive passes streams[0].frequency as the instance count), an
/// INSTANCEDATA stream steps once per instance and isn't offset by the base vertex (wined3d
/// context.c: divisor 1), and a non-indexed draw draws one instance, the instance stream still
/// read at instance 0. The table and the pixel checks are the test's, whose expectations
/// are Windows' (no todo_wine); the device is 64x48 instead of 640x480, the pixels scaled.
#[test]
fn stream_test_instances() {
    in_own_process(concat!(module_path!(), "::stream_test_instances"), || {
        if super::gltest::context().is_none() {
            return;
        }
        // (idxVertex, idxColor, idxInstance, colors 1-4, strVertex, strColor, strInstance,
        // explicit_zero_freq)
        type Case = (u32, u32, u32, [u32; 4], u32, u32, u32, u32);
        const R: u32 = 0x00ff_0000;
        const W: u32 = 0x00ff_ffff;
        let cases: [Case; 16] = [
            (4, 4, 1, [R, R, R, R], 0, 1, 2, 0),
            (3, 4, 1, [R, R, R, W], 0, 1, 2, 0),
            (2, 4, 1, [R, R, W, W], 0, 1, 2, 0),
            (1, 4, 1, [R, W, W, W], 0, 1, 2, 0),
            (4, 3, 1, [R, R, R, R], 0, 1, 2, 0),
            (4, 2, 1, [R, R, R, R], 0, 1, 2, 0),
            (4, 1, 1, [R, R, R, R], 0, 1, 2, 0),
            (4, 0, 1, [R, R, R, R], 0, 1, 2, 0),
            (3, 3, 1, [R, R, R, W], 0, 1, 2, 0),
            (4, 4, 1, [R, R, R, R], 1, 0, 2, 0),
            (4, 4, 1, [R, R, R, R], 0, 2, 1, 0),
            (4, 4, 1, [R, R, R, R], 2, 0, 1, 0),
            (3, 4, 1, [R, W, W, W], 2, 3, 1, 1),
            (4, 3, 1, [R, R, W, W], 2, 3, 1, 2),
            (1, 3, 1, [R, R, R, W], 2, 3, 1, 3),
            (0, 0, 1, [R, R, R, R], 2, 3, 1, 4),
        ];
        // vs_1_1: dcl_position v0, dcl_color0 v1, dcl_texcoord v2; mov r0, v0;
        // add oPos, r0, v2; mov oD0, v1.
        const SHADER: [u32; 20] = [
            0xfffe0101, 0x0000001f, 0x80000000, 0x900f0000, 0x0000001f, 0x8000000a, 0x900f0001,
            0x0000001f, 0x80000005, 0x900f0002, 0x00000001, 0x800f0000, 0x90e40000, 0x00000002,
            0xc00f0000, 0x80e40000, 0x90e40002, 0x00000001, 0xd00f0000, 0x90e40001,
        ];
        let quad: [[f32; 3]; 4] = [
            [-0.5, -0.5, 1.1],
            [-0.5, 0.5, 1.1],
            [0.5, -0.5, 1.1],
            [0.5, 0.5, 1.1],
        ];
        let instancepos: [[f32; 3]; 4] = [
            [-0.6, -0.6, 0.0],
            [0.6, -0.6, 0.0],
            [0.6, 0.6, 0.0],
            [-0.6, 0.6, 0.0],
        ];
        let f32s = |v: &[f32]| -> Vec<u8> { v.iter().flat_map(|f| f.to_le_bytes()).collect() };
        let quad = f32s(quad.as_flattened());
        let vertcolor = f32s(&[1.0f32, 0.0, 0.0, 1.0].repeat(4));
        let instancepos = f32s(instancepos.as_flattened());
        let indices: Vec<u8> = [0u16, 1, 2, 2, 1, 3]
            .iter()
            .flat_map(|i| i.to_le_bytes())
            .collect();

        let mut ctx = crate::test_util::context_with(0x10_0000);
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0xd_0000);
        unsafe {
            IDirect3D9::VTABLE = 0x7200;
            IDirect3DDevice9::VTABLE = 0x7204;
            IDirect3DSurface9::VTABLE = 0x7208;
            IDirect3DSwapChain9::VTABLE = 0x720c;
            let ret = crate::test_util::RET;
            IDirect3DVertexDeclaration9::VTABLE = ret;
            IDirect3DVertexShader9::VTABLE = ret;
            IDirect3DVertexBuffer9::VTABLE = ret;
            IDirect3DIndexBuffer9::VTABLE = ret;
            IDirect3DStateBlock9::VTABLE = ret;
        }
        let (w, h) = (64u32, 48u32);
        let host = crate::user32::create_host_window("t", w, h);
        let d3d = Direct3DCreate9(&mut ctx, 32);
        const A: u32 = 0x2000;
        const OUT: u32 = 0x5000;
        let mut pp = [0u32; 14];
        (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8]) = (w, h, D3DFMT_X8R8G8B8, 1, 1, 1);
        ctx.memory.write(A, pp);
        assert_eq!(
            IDirect3D9::CreateDevice(&mut ctx, d3d, 0, 1, host.to_raw(), 0x40, A, OUT),
            S_OK
        );
        let dev = ctx.memory.read::<u32>(OUT);
        use IDirect3DDevice9 as D;

        // Buffers, as the test makes them (managed vertex buffers, a default-pool index buffer).
        let buffer = |ctx: &mut Context, bytes: &[u8], index: bool| -> u32 {
            let len = bytes.len() as u32;
            let hr = if index {
                D::CreateIndexBuffer(ctx, dev, len, 0, 101, 0, OUT, 0)
            } else {
                D::CreateVertexBuffer(ctx, dev, len, 0, 0, 1, OUT, 0)
            };
            assert_eq!(hr, S_OK);
            let b = ctx.memory.read::<u32>(OUT);
            let hr = if index {
                IDirect3DIndexBuffer9::Lock(ctx, b, 0, len, OUT, 0)
            } else {
                IDirect3DVertexBuffer9::Lock(ctx, b, 0, len, OUT, 0)
            };
            assert_eq!(hr, S_OK);
            let p = ctx.memory.read::<u32>(OUT);
            assert!(crate::guest::write_bytes(&mut ctx.memory, p, bytes));
            b
        };
        let vb = buffer(&mut ctx, &quad, false);
        let vb2 = buffer(&mut ctx, &vertcolor, false);
        let vb3 = buffer(&mut ctx, &instancepos, false);
        let ib = buffer(&mut ctx, &indices, true);

        const CODE: u32 = 0x6000;
        ctx.memory.write(CODE, SHADER);
        ctx.memory.write::<u32>(CODE + 80, 0x0000ffff);
        assert_eq!(D::CreateVertexShader(&mut ctx, dev, CODE, OUT), S_OK);
        let shader = ctx.memory.read::<u32>(OUT);
        assert_eq!(D::SetVertexShader(&mut ctx, dev, shader), S_OK);
        assert_eq!(D::SetIndices(&mut ctx, dev, ib), S_OK);

        let (idx, inst) = (STREAMSOURCE_INDEXEDDATA, STREAMSOURCE_INSTANCEDATA);
        let backbuffer = {
            assert_eq!(D::GetBackBuffer(&mut ctx, dev, 0, 0, 0, OUT), S_OK);
            ctx.memory.read::<u32>(OUT)
        };
        // getPixelColor at the test's 640x480 coordinates, scaled: 0x00RRGGBB.
        let pixel = |ctx: &mut Context, x: u32, y: u32| -> u32 {
            let (x, y) = (x * w / 640, y * h / 480);
            let px = backend::read_rgba(ctx, &mut lock(), backbuffer).expect("read back");
            let p = &px[((y * w + x) * 4) as usize..][..3];
            (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32
        };
        const DECL: u32 = 0x6100;
        for (i, &(iv, ic, ii, colors, sv, sc, si, zero)) in cases.iter().enumerate() {
            // {stream, 0, type, DEFAULT, usage, 0}: POSITION FLOAT3, COLOR FLOAT4, TEXCOORD
            // FLOAT3; D3DDECL_END.
            let el = |s: u32, ty: u32, usage: u32| [s, ty | usage << 16];
            let decl: Vec<u32> = [el(sv, 2, 0), el(sc, 3, 10), el(si, 2, 5), [0xff, 17]].concat();
            let decl: [u32; 8] = decl.try_into().unwrap();
            ctx.memory.write(DECL, decl);
            assert_eq!(D::CreateVertexDeclaration(&mut ctx, dev, DECL, OUT), S_OK);
            let p_decl = ctx.memory.read::<u32>(OUT);
            assert_eq!(D::Clear(&mut ctx, dev, 0, 0, 1, 0xffff_ffff, 1.0, 0), S_OK);
            assert_eq!(D::BeginScene(&mut ctx, dev), S_OK);
            assert_eq!(D::SetVertexDeclaration(&mut ctx, dev, p_decl), S_OK);
            if sv != 0 && sc != 0 && si != 0 {
                assert_eq!(D::SetStreamSourceFreq(&mut ctx, dev, 0, idx | zero), S_OK);
            }
            assert_eq!(D::SetStreamSourceFreq(&mut ctx, dev, sv, idx | iv), S_OK);
            assert_eq!(D::SetStreamSource(&mut ctx, dev, sv, vb, 0, 12), S_OK);
            assert_eq!(D::SetStreamSourceFreq(&mut ctx, dev, sc, idx | ic), S_OK);
            assert_eq!(D::SetStreamSource(&mut ctx, dev, sc, vb2, 0, 16), S_OK);
            assert_eq!(D::SetStreamSourceFreq(&mut ctx, dev, si, inst | ii), S_OK);
            assert_eq!(D::SetStreamSource(&mut ctx, dev, si, vb3, 0, 12), S_OK);

            // Non-indexed: a single instance.
            assert_eq!(D::DrawPrimitive(&mut ctx, dev, 4, 0, 1), S_OK);
            assert_eq!(D::EndScene(&mut ctx, dev), S_OK);
            for (x, y, want) in [
                (200, 340, colors[0]),
                (400, 340, W),
                (400, 180, W),
                (200, 180, W),
            ] {
                assert_eq!(pixel(&mut ctx, x, y), want, "case {i}, draw, ({x}, {y})");
            }

            assert_eq!(D::Clear(&mut ctx, dev, 0, 0, 1, 0xffff_ffff, 1.0, 0), S_OK);
            assert_eq!(D::BeginScene(&mut ctx, dev), S_OK);
            assert_eq!(
                D::DrawIndexedPrimitive(&mut ctx, dev, 4, 0, 0, 4, 0, 2),
                S_OK
            );
            assert_eq!(D::EndScene(&mut ctx, dev), S_OK);
            // The test's reset, its stream numbers as it has them (idxColor and idxInstance).
            for s in [sv, ic, ii] {
                assert_eq!(D::SetStreamSourceFreq(&mut ctx, dev, s, 1), S_OK);
                assert_eq!(D::SetStreamSource(&mut ctx, dev, s, 0, 0, 0), S_OK);
            }
            for (x, y, want) in [
                (160, 360, colors[0]),
                (480, 360, colors[1]),
                (480, 120, colors[2]),
                (160, 120, colors[3]),
            ] {
                assert_eq!(pixel(&mut ctx, x, y), want, "case {i}, indexed, ({x}, {y})");
            }
            IDirect3DVertexDeclaration9::Release(&mut ctx, p_decl);
        }
        let _ = (vb, vb2, vb3);
    });
}

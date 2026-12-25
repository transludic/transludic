// SPDX-License-Identifier: Apache-2.0
// validate_shaders restates Wine's test data (found by the provenance review, issue 628 follow-
// up); the rest is this project's.
// Wine 12.0-rc1 dlls/d3d8/tests/device.c:
//   Copyright (C) 2006 Vitaliy Margolen
//   Copyright (C) 2006 Chris Robinson
//   Copyright (C) 2006 Louis Lenders
//   Copyright 2006-2007 Henri Verbeet
//   Copyright 2006-2007, 2011-2013 Stefan Dösinger for CodeWeavers
//   Copyright 2013 Henri Verbeet for CodeWeavers
// Wine 12.0-rc1 dlls/d3d8/d3d8_main.c:
//   Copyright 2005 Oliver Stieber
//! d3d8 on the d3d9 device, method by method: what d3d8 does differently from d3d9 (Wine's
//! dlls/d3d8/device.c, checked by its tests/device.c and tests/stateblock.c), through the
//! IDirect3D8/IDirect3DDevice8 methods themselves. Each test runs in a process of its own
//! (d3d9's device is global state).
// provenance-default: wine-informed (back-fill 2026-12-08: this file's Wine cites; plans/PROVENANCE.md in deusex-web)

use super::translate::caps;
use super::*;
use crate::d3d9::shader::{asm, reg};
use crate::test_util::{context, in_own_process};

/// Cube texture levels (issue 1041), in a module of their own beside these tests.
mod cube_levels;

/// Guest memory: arguments at A.., results at OUT.., the heap at 0x9000 (the stack is below
/// 0x8000).
const A: u32 = 0x2000;
const OUT: u32 = 0x5000;

/// Each interface's vtable address stands in for its exports (com::new_object looks them up in
/// a program's layout, which a unit test has none of): distinct, so a test can tell which
/// interface an object was given. Nothing calls through them.
const VT_D3D: u32 = 0x7100;
const VT_DEVICE: u32 = 0x7104;
const VT_SWAPCHAIN: u32 = 0x7108;
const VT_SURFACE: u32 = 0x710c;
const VT_VOLUME: u32 = 0x7110;
const VT_VB: u32 = 0x7114;
const VT_IB: u32 = 0x7118;
const VT_TEXTURE: u32 = 0x711c;
const VT_CUBE: u32 = 0x7120;
const VT_VOLTEX: u32 = 0x7124;

const VT_D3D9: u32 = 0x7200;
const VT_DEVICE9: u32 = 0x7204;
const VT_SURFACE9: u32 = 0x7208;

const W: u32 = 16;
const H: u32 = 16;
const D3DFMT_A8R8G8B8: u32 = 21;
const D3DFMT_D24S8: u32 = 75;

pub(super) fn setup() -> Context {
    let ctx = context();
    kernel32::init_state(0, 0..0);
    kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    unsafe {
        IDirect3D8::VTABLE = VT_D3D;
        IDirect3DDevice8::VTABLE = VT_DEVICE;
        IDirect3DSwapChain8::VTABLE = VT_SWAPCHAIN;
        IDirect3DSurface8::VTABLE = VT_SURFACE;
        IDirect3DVolume8::VTABLE = VT_VOLUME;
        IDirect3DVertexBuffer8::VTABLE = VT_VB;
        IDirect3DIndexBuffer8::VTABLE = VT_IB;
        IDirect3DTexture8::VTABLE = VT_TEXTURE;
        IDirect3DCubeTexture8::VTABLE = VT_CUBE;
        IDirect3DVolumeTexture8::VTABLE = VT_VOLTEX;
        d3d9::IDirect3D9::VTABLE = VT_D3D9;
        d3d9::IDirect3DDevice9::VTABLE = VT_DEVICE9;
        d3d9::IDirect3DSurface9::VTABLE = VT_SURFACE9;
        d3d9::IDirect3DSwapChain9::VTABLE = VT_SURFACE9 + 4;
        let ret = crate::test_util::RET;
        d3d9::IDirect3DVertexDeclaration9::VTABLE = ret;
        d3d9::IDirect3DVertexShader9::VTABLE = ret;
        d3d9::IDirect3DPixelShader9::VTABLE = ret;
        d3d9::IDirect3DStateBlock9::VTABLE = ret;
    }
    ctx
}

/// D3DPRESENT_PARAMETERS (d3d8): a WxH windowed X8R8G8B8 back buffer, DISCARD, a D24S8 depth
/// buffer.
fn present_params() -> [u32; 13] {
    [
        W,
        H,
        D3DFMT_X8R8G8B8,
        1,
        0,
        1,
        0,
        1,
        1,
        D3DFMT_D24S8,
        0,
        0,
        0,
    ]
}

/// Direct3DCreate8 and a device: (IDirect3D8, IDirect3DDevice8).
pub(super) fn device(ctx: &mut Context) -> (u32, u32) {
    let d3d = Direct3DCreate8(ctx, 220);
    assert_ne!(d3d, 0);
    ctx.memory.write(A, present_params());
    assert_eq!(
        IDirect3D8::CreateDevice(ctx, d3d, 0, 1, 0, 0x40, A, OUT),
        S_OK
    );
    let dev = ctx.memory.read::<u32>(OUT);
    assert_ne!(dev, 0);
    (d3d, dev)
}

fn vtable(ctx: &Context, obj: u32) -> u32 {
    ctx.memory.read::<u32>(obj)
}

fn out(ctx: &Context) -> u32 {
    ctx.memory.read::<u32>(OUT)
}

fn faked(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|s| s.1 == "d3d8" && s.2.contains(what))
}

/// CreateDevice: the device and everything it hands out have d3d8's interfaces; the present
/// parameters are d3d8's (13 words) and written back; Wine's checks refuse a bad swap effect, a
/// fourth back buffer and an unknown interval; the device holds its IDirect3D8.
/// Wine: tests/device.c test_reset, test_swapchain, test_refcount.
#[test]
fn device_has_d3d8_interfaces() {
    in_own_process(
        concat!(module_path!(), "::device_has_d3d8_interfaces"),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate8(&mut ctx, 220);
            assert_eq!(vtable(&ctx, d3d), VT_D3D);
            for (i, v) in [(5, 0), (5, 5), (3, 4), (12, 3)] {
                let mut p = present_params();
                p[i] = v;
                ctx.memory.write(A, p);
                assert_eq!(
                    IDirect3D8::CreateDevice(&mut ctx, d3d, 0, 1, 0, 0x40, A, OUT),
                    D3DERR_INVALIDCALL,
                    "word {i} = {v}"
                );
                assert_eq!(out(&ctx), 0);
            }
            ctx.memory.write(A, present_params());
            assert_eq!(
                IDirect3D8::CreateDevice(&mut ctx, d3d, 1, 1, 0, 0x40, A, OUT),
                D3DERR_INVALIDCALL,
                "adapter 1"
            );
            let refs_before = d3d9::lock().objects[&d3d].refs;
            assert_eq!(
                IDirect3D8::CreateDevice(&mut ctx, d3d, 0, 1, 0, 0x40, A, OUT),
                S_OK
            );
            let dev = out(&ctx);
            assert_eq!(vtable(&ctx, dev), VT_DEVICE);
            assert_eq!(d3d9::lock().objects[&d3d].refs, refs_before + 1);
            assert_eq!(ctx.memory.read::<[u32; 13]>(A), present_params());
            assert_eq!(IDirect3DDevice8::GetDirect3D(&mut ctx, dev, OUT), S_OK);
            assert_eq!(out(&ctx), d3d);
            assert_eq!(
                IDirect3DDevice8::GetDirect3D(&mut ctx, dev, 0),
                D3DERR_INVALIDCALL
            );

            assert_eq!(
                IDirect3DDevice8::GetBackBuffer(&mut ctx, dev, 0, 0, OUT),
                S_OK
            );
            let bb = out(&ctx);
            assert_eq!(vtable(&ctx, bb), VT_SURFACE);
            assert_eq!(IDirect3DSurface8::Release(&mut ctx, bb), 0);
            // One implicit swap chain with one back buffer.
            assert_eq!(
                IDirect3DDevice8::GetBackBuffer(&mut ctx, dev, 1, 0, OUT),
                D3DERR_INVALIDCALL
            );
            assert_eq!(out(&ctx), 0);
            assert_eq!(
                IDirect3DDevice8::GetDepthStencilSurface(&mut ctx, dev, OUT),
                S_OK
            );
            let ds = out(&ctx);
            assert_eq!(vtable(&ctx, ds), VT_SURFACE);
            IDirect3DSurface8::Release(&mut ctx, ds);
            assert_eq!(IDirect3DDevice8::GetRenderTarget(&mut ctx, dev, OUT), S_OK);
            assert_eq!(out(&ctx), bb);
            IDirect3DSurface8::Release(&mut ctx, bb);

            assert_eq!(
                IDirect3DDevice8::CreateTexture(&mut ctx, dev, 8, 8, 0, 0, D3DFMT_A8R8G8B8, 1, OUT),
                S_OK
            );
            let tex = out(&ctx);
            assert_eq!(vtable(&ctx, tex), VT_TEXTURE);
            assert_eq!(IDirect3DTexture8::GetLevelCount(&mut ctx, tex), 4);
            assert_eq!(
                IDirect3DTexture8::GetSurfaceLevel(&mut ctx, tex, 1, OUT),
                S_OK
            );
            let level = out(&ctx);
            assert_eq!(vtable(&ctx, level), VT_SURFACE);
            // QueryInterface answers the object itself.
            assert_eq!(
                IDirect3DSurface8::QueryInterface(&mut ctx, level, A, OUT),
                S_OK
            );
            assert_eq!(out(&ctx), level);
            IDirect3DSurface8::Release(&mut ctx, level);
            IDirect3DSurface8::Release(&mut ctx, level);
            assert_eq!(IDirect3DTexture8::Release(&mut ctx, tex), 0);

            assert_eq!(
                IDirect3DDevice8::CreateCubeTexture(
                    &mut ctx,
                    dev,
                    4,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    1,
                    OUT
                ),
                S_OK
            );
            assert_eq!(vtable(&ctx, out(&ctx)), VT_CUBE);
            assert_eq!(
                IDirect3DDevice8::CreateVolumeTexture(
                    &mut ctx,
                    dev,
                    4,
                    4,
                    2,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    1,
                    OUT
                ),
                S_OK
            );
            let vt = out(&ctx);
            assert_eq!(vtable(&ctx, vt), VT_VOLTEX);
            assert_eq!(
                IDirect3DVolumeTexture8::GetVolumeLevel(&mut ctx, vt, 0, OUT),
                S_OK
            );
            assert_eq!(vtable(&ctx, out(&ctx)), VT_VOLUME);
            assert_eq!(
                IDirect3DDevice8::CreateVertexBuffer(&mut ctx, dev, 64, 0, 0, 1, OUT),
                S_OK
            );
            assert_eq!(vtable(&ctx, out(&ctx)), VT_VB);
            assert_eq!(
                IDirect3DDevice8::CreateIndexBuffer(&mut ctx, dev, 64, 0, 101, 1, OUT),
                S_OK
            );
            assert_eq!(vtable(&ctx, out(&ctx)), VT_IB);
        },
    );
}

/// After a d3d8 device, Direct3DCreate9 is an IDirect3D9 and its device a d3d9 one with d3d9's
/// interfaces; a d3d8 probe after a d3d9 device leaves the device's IDirect3D9 its own.
#[test]
fn d3d9_after_d3d8() {
    in_own_process(concat!(module_path!(), "::d3d9_after_d3d8"), || {
        let mut ctx = setup();
        let (d3d8, _) = device(&mut ctx);
        assert_eq!(d3d9::lock().d3d, d3d8);
        let d9 = d3d9::Direct3DCreate9(&mut ctx, 32);
        assert_eq!(vtable(&ctx, d9), VT_D3D9);
        let mut pp9 = [0u32; 14];
        (pp9[0], pp9[1], pp9[2], pp9[3], pp9[6], pp9[8]) = (W, H, D3DFMT_X8R8G8B8, 1, 1, 1);
        ctx.memory.write(A, pp9);
        assert_eq!(
            d3d9::IDirect3D9::CreateDevice(&mut ctx, d9, 0, 1, 0, 0x40, A, OUT),
            S_OK
        );
        let dev9 = out(&ctx);
        assert_eq!(vtable(&ctx, dev9), VT_DEVICE9);
        assert!(!d3d9::lock().d3d8);
        assert_eq!(
            d3d9::IDirect3DDevice9::GetBackBuffer(&mut ctx, dev9, 0, 0, 0, OUT),
            S_OK
        );
        assert_eq!(vtable(&ctx, out(&ctx)), VT_SURFACE9);
        // A d3d8 probe now: not the device's.
        let probe = Direct3DCreate8(&mut ctx, 220);
        assert_eq!(vtable(&ctx, probe), VT_D3D);
        assert_eq!(
            d3d9::IDirect3DDevice9::GetDirect3D(&mut ctx, dev9, OUT),
            S_OK
        );
        assert_eq!(out(&ctx), d9);
        DebugSetMute(&mut ctx);
    });
}

/// Wine's creation refusals: no format, D3DUSAGE_WRITEONLY textures, render target or depth
/// stencil volume textures and buffers, D3DPOOL_SCRATCH buffers.
/// Wine: dlls/d3d8/texture.c, buffer.c; tests/device.c test_texture_stage_states..., test_resource_type.
#[test]
fn creation_refusals() {
    in_own_process(concat!(module_path!(), "::creation_refusals"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        let bad = D3DERR_INVALIDCALL;
        assert_eq!(
            IDirect3DDevice8::CreateTexture(&mut ctx, dev, 4, 4, 1, 0, 0, 1, OUT),
            bad
        );
        assert_eq!(
            IDirect3DDevice8::CreateTexture(
                &mut ctx,
                dev,
                4,
                4,
                1,
                D3DUSAGE_WRITEONLY,
                D3DFMT_A8R8G8B8,
                1,
                OUT
            ),
            bad
        );
        assert_eq!(
            IDirect3DDevice8::CreateCubeTexture(
                &mut ctx,
                dev,
                4,
                1,
                D3DUSAGE_WRITEONLY,
                D3DFMT_A8R8G8B8,
                1,
                OUT
            ),
            bad
        );
        assert_eq!(
            IDirect3DDevice8::CreateVolumeTexture(
                &mut ctx,
                dev,
                4,
                4,
                4,
                1,
                D3DUSAGE_RENDERTARGET,
                D3DFMT_A8R8G8B8,
                0,
                OUT
            ),
            bad
        );
        assert_eq!(
            IDirect3DDevice8::CreateVertexBuffer(&mut ctx, dev, 64, 0, 0, D3DPOOL_SCRATCH, OUT),
            bad
        );
        assert_eq!(
            IDirect3DDevice8::CreateIndexBuffer(
                &mut ctx,
                dev,
                64,
                D3DUSAGE_DEPTHSTENCIL,
                101,
                0,
                OUT
            ),
            bad
        );
        assert_eq!(
            IDirect3DDevice8::CreateRenderTarget(&mut ctx, dev, 4, 4, 0, 0, 1, OUT),
            bad
        );
        assert_eq!(
            IDirect3DDevice8::CreateDepthStencilSurface(&mut ctx, dev, 4, 4, 0, 0, OUT),
            bad
        );
    });
}

/// ZBIAS is DEPTHBIAS (an integer, read back as one), EDGEANTIALIAS ANTIALIASEDLINEENABLE; the
/// d3d8-only states start at wined3d's defaults and their other values are flagged; POINTSIZE_MIN
/// starts at 0. Wine: device.c wined3d_render_state_from_d3d, device_init; tests/device.c
/// test_render_state defaults.
#[test]
fn render_states() {
    in_own_process(concat!(module_path!(), "::render_states"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        let get = |ctx: &mut Context, s: u32| {
            assert_eq!(IDirect3DDevice8::GetRenderState(ctx, dev, s, OUT), S_OK);
            out(ctx)
        };
        assert_eq!(get(&mut ctx, 164), 1.0f32.to_bits()); // PATCHSEGMENTS
        assert_eq!(get(&mut ctx, 155), 0); // POINTSIZE_MIN
        assert_eq!(get(&mut ctx, 47), 0);
        assert_eq!(IDirect3DDevice8::SetRenderState(&mut ctx, dev, 47, 5), S_OK);
        assert_eq!(get(&mut ctx, 47), 5);
        assert_eq!(d3d9::lock().render_states[195], 5);
        // Applied as a depth offset now (issue 1033), so not flagged.
        assert!(!faked("D3DRS_ZBIAS"));
        assert_eq!(IDirect3DDevice8::SetRenderState(&mut ctx, dev, 40, 1), S_OK);
        assert_eq!(d3d9::lock().render_states[176], 1);
        assert_eq!(get(&mut ctx, 40), 1);
        assert!(!faked("D3DRS_LINEPATTERN"));
        assert_eq!(
            IDirect3DDevice8::SetRenderState(&mut ctx, dev, 10, 0x10001),
            S_OK
        );
        assert!(faked("D3DRS_LINEPATTERN"));
        assert_eq!(get(&mut ctx, 10), 0x10001);
        assert_eq!(
            IDirect3DDevice8::SetRenderState(&mut ctx, dev, 154, 0x7fa0_5000),
            S_OK
        );
        assert!(faked("RESZ"));
        assert_eq!(
            IDirect3DDevice8::GetRenderState(&mut ctx, dev, 7, 0),
            D3DERR_INVALIDCALL
        );
    });
}

/// Texture stage states 13-21 and 25 are the d3d9 sampler states, by index and without value
/// conversion; 12 and past 28 are ignored with D3D_OK. Wine: device.c tss_lookup.
#[test]
fn texture_stage_states() {
    in_own_process(concat!(module_path!(), "::texture_stage_states"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        let set = |ctx: &mut Context, st: u32, t: u32, v: u32| {
            assert_eq!(
                IDirect3DDevice8::SetTextureStageState(ctx, dev, st, t, v),
                S_OK
            )
        };
        let get = |ctx: &mut Context, st: u32, t: u32| {
            assert_eq!(
                IDirect3DDevice8::GetTextureStageState(ctx, dev, st, t, OUT),
                S_OK
            );
            out(ctx)
        };
        set(&mut ctx, 1, 16, 2); // MAGFILTER LINEAR
        set(&mut ctx, 1, 25, 3); // ADDRESSW CLAMP
        set(&mut ctx, 1, 18, 1); // MIPFILTER POINT: no D3DTFP conversion
        set(&mut ctx, 1, 1, 4); // COLOROP MODULATE
        {
            let st = d3d9::lock();
            assert_eq!(st.sampler_states[1][5], 2);
            assert_eq!(st.sampler_states[1][3], 3);
            assert_eq!(st.sampler_states[1][7], 1);
            assert_eq!(st.stage_states[1][1], 4);
        }
        assert_eq!(get(&mut ctx, 1, 16), 2);
        assert_eq!(get(&mut ctx, 1, 25), 3);
        assert_eq!(get(&mut ctx, 1, 1), 4);
        ctx.memory.write::<u32>(OUT, 0xdead);
        set(&mut ctx, 1, 12, 7);
        set(&mut ctx, 1, 40, 7);
        assert_eq!(get(&mut ctx, 1, 12), 0xdead);
    });
}

/// A d3d8 vertex declaration of position and diffuse with a vs_1_1 that has no dcls.
fn vs_decl_and_code() -> (Vec<u32>, Vec<u32>) {
    let decl = vec![
        0x2000_0000, // D3DVSD_STREAM(0)
        0x4002_0000, // D3DVSD_REG(v0, FLOAT3)
        0x4004_0005, // D3DVSD_REG(v5, D3DCOLOR)
        translate::D3DVSD_END,
    ];
    let code = vec![
        asm::vs(1, 1),
        asm::ins(crate::d3d9::shader::op::MOV),
        asm::dst(reg::RASTOUT, 0, 0xf),
        asm::src(reg::INPUT, 0, "xyzw", 0),
        asm::ins(crate::d3d9::shader::op::MOV),
        asm::dst(reg::ATTROUT, 0, 0xf),
        asm::src(reg::INPUT, 5, "xyzw", 0),
        0x0000_ffff,
    ];
    (decl, code)
}

/// CreateVertexShader/SetVertexShader/GetVertexShader/DeleteVertexShader and the getters.
/// Wine: device.c d3d8_device_*VertexShader*; tests/device.c test_shader, test_vshader_input.
#[test]
fn vertex_shaders() {
    in_own_process(concat!(module_path!(), "::vertex_shaders"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        let (decl, code) = vs_decl_and_code();
        let (decl_at, code_at) = (A, A + 0x100);
        write_words(&mut ctx, decl_at, &decl);
        write_words(&mut ctx, code_at, &code);
        assert_eq!(
            IDirect3DDevice8::CreateVertexShader(&mut ctx, dev, decl_at, code_at, OUT, 0),
            S_OK
        );
        let h = out(&ctx);
        assert!(h > translate::VS_HIGHESTFIXEDFXF, "{h:#x}");
        // A fixed-function declaration (no code) too.
        assert_eq!(
            IDirect3DDevice8::CreateVertexShader(&mut ctx, dev, decl_at, 0, OUT, 0),
            S_OK
        );
        let ff = out(&ctx);
        assert_eq!(ff, h + 1);

        assert_eq!(IDirect3DDevice8::SetVertexShader(&mut ctx, dev, h), S_OK);
        assert_eq!(IDirect3DDevice8::GetVertexShader(&mut ctx, dev, OUT), S_OK);
        assert_eq!(out(&ctx), h);
        // The d3d9 shader has the dcls d3d8's byte code lacks.
        let vs9 = d3d9::lock().vertex_shader;
        let blob = d3d9::lock().objects[&vs9].blob.clone();
        let sh = crate::d3d9::shader::parse(&crate::d3d9::shader::tokens(&blob)).unwrap();
        let dcls = sh
            .ins
            .iter()
            .filter(|i| i.op == crate::d3d9::shader::op::DCL)
            .count();
        assert_eq!(dcls, 2);

        // The declaration and function as given.
        assert_eq!(
            IDirect3DDevice8::GetVertexShaderDeclaration(&mut ctx, dev, h, 0, OUT),
            S_OK
        );
        assert_eq!(out(&ctx), 16);
        ctx.memory.write::<u32>(OUT, 8);
        assert_eq!(
            IDirect3DDevice8::GetVertexShaderDeclaration(&mut ctx, dev, h, A + 0x400, OUT),
            D3DERR_INVALIDCALL
        );
        ctx.memory.write::<u32>(OUT, 16);
        assert_eq!(
            IDirect3DDevice8::GetVertexShaderDeclaration(&mut ctx, dev, h, A + 0x400, OUT),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 4]>(A + 0x400).to_vec(), decl);
        ctx.memory.write::<u32>(OUT, 64);
        assert_eq!(
            IDirect3DDevice8::GetVertexShaderFunction(&mut ctx, dev, h, A + 0x400, OUT),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 8]>(A + 0x400).to_vec(), code);
        assert_eq!(
            IDirect3DDevice8::GetVertexShaderFunction(&mut ctx, dev, ff, 0, OUT),
            S_OK
        );
        assert_eq!(out(&ctx), 0);

        // 0: no shader, and FVF 0's (empty) declaration, as Wine binds.
        assert_eq!(IDirect3DDevice8::SetVertexShader(&mut ctx, dev, 0), S_OK);
        assert_eq!(IDirect3DDevice8::GetVertexShader(&mut ctx, dev, OUT), S_OK);
        assert_eq!(out(&ctx), 0);
        {
            let st = d3d9::lock();
            assert_eq!(st.vertex_shader, 0);
            assert_eq!(st.fvf_decls.get(&0), Some(&st.vertex_declaration));
        }
        // An FVF.
        assert_eq!(
            IDirect3DDevice8::SetVertexShader(&mut ctx, dev, 0x142),
            S_OK
        );
        assert_eq!(IDirect3DDevice8::GetVertexShader(&mut ctx, dev, OUT), S_OK);
        assert_eq!(out(&ctx), 0x142);
        assert_eq!(d3d9::lock().vertex_shader, 0);
        // A handle that isn't one.
        assert_eq!(
            IDirect3DDevice8::SetVertexShader(&mut ctx, dev, h + 10),
            D3DERR_INVALIDCALL
        );

        // Deleting the bound shader unbinds it; its handle is then refused, and reused.
        assert_eq!(IDirect3DDevice8::SetVertexShader(&mut ctx, dev, h), S_OK);
        assert_eq!(IDirect3DDevice8::DeleteVertexShader(&mut ctx, dev, h), S_OK);
        assert_eq!(d3d9::lock().vertex_shader, 0);
        assert_eq!(
            IDirect3DDevice8::DeleteVertexShader(&mut ctx, dev, h),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            IDirect3DDevice8::GetVertexShaderDeclaration(&mut ctx, dev, h, 0, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            IDirect3DDevice8::CreateVertexShader(&mut ctx, dev, decl_at, code_at, OUT, 0),
            S_OK
        );
        assert_eq!(out(&ctx), h);

        // A non-FLOAT3 normal for the fixed-function pipeline, and vs_2_0, are refused.
        write_words(
            &mut ctx,
            decl_at,
            &[0x2000_0000, 0x4004_0003, translate::D3DVSD_END],
        );
        assert_eq!(
            IDirect3DDevice8::CreateVertexShader(&mut ctx, dev, decl_at, 0, OUT, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(out(&ctx), 0);
        write_words(&mut ctx, decl_at, &decl);
        ctx.memory.write::<u32>(code_at, asm::vs(2, 0));
        assert_eq!(
            IDirect3DDevice8::CreateVertexShader(&mut ctx, dev, decl_at, code_at, OUT, 0),
            D3DERR_INVALIDCALL
        );

        // Constants: 256 at most.
        assert_eq!(
            IDirect3DDevice8::SetVertexShaderConstant(&mut ctx, dev, 255, A + 0x400, 2),
            D3DERR_INVALIDCALL
        );
        ctx.memory
            .write::<[f32; 4]>(A + 0x400, [1.0, 2.0, 3.0, 4.0]);
        assert_eq!(
            IDirect3DDevice8::SetVertexShaderConstant(&mut ctx, dev, 255, A + 0x400, 1),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::GetVertexShaderConstant(&mut ctx, dev, 255, OUT, 1),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[f32; 4]>(OUT), [1.0, 2.0, 3.0, 4.0]);
    });
}

/// Pixel shaders: ps 1.x only, handles from the same table as vertex shaders, 8 constants.
/// Wine: device.c d3d8_device_*PixelShader*.
#[test]
fn pixel_shaders() {
    in_own_process(concat!(module_path!(), "::pixel_shaders"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        let code = [
            asm::ps(1, 1),
            asm::ins(crate::d3d9::shader::op::MOV),
            asm::dst(reg::TEMP, 0, 0xf),
            asm::src(reg::INPUT, 0, "xyzw", 0),
            0x0000_ffff,
        ];
        write_words(&mut ctx, A, &code);
        assert_eq!(
            IDirect3DDevice8::CreatePixelShader(&mut ctx, dev, A, OUT),
            S_OK
        );
        let h = out(&ctx);
        assert!(h > translate::VS_HIGHESTFIXEDFXF);
        assert_eq!(IDirect3DDevice8::GetPixelShader(&mut ctx, dev, OUT), S_OK);
        assert_eq!(out(&ctx), 0);
        assert_eq!(IDirect3DDevice8::SetPixelShader(&mut ctx, dev, h), S_OK);
        assert_eq!(IDirect3DDevice8::GetPixelShader(&mut ctx, dev, OUT), S_OK);
        assert_eq!(out(&ctx), h);
        ctx.memory.write::<u32>(OUT, 20);
        assert_eq!(
            IDirect3DDevice8::GetPixelShaderFunction(&mut ctx, dev, h, A + 0x100, OUT),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 5]>(A + 0x100), code);
        assert_eq!(
            IDirect3DDevice8::GetPixelShaderConstant(&mut ctx, dev, 7, OUT, 2),
            D3DERR_INVALIDCALL
        );
        ctx.memory.write::<[f32; 4]>(A + 0x200, [0.5; 4]);
        assert_eq!(
            IDirect3DDevice8::SetPixelShaderConstant(&mut ctx, dev, 7, A + 0x200, 1),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::GetPixelShaderConstant(&mut ctx, dev, 7, OUT, 1),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[f32; 4]>(OUT), [0.5; 4]);
        assert_eq!(IDirect3DDevice8::DeletePixelShader(&mut ctx, dev, h), S_OK);
        assert_eq!(d3d9::lock().pixel_shader, 0);
        assert_eq!(
            IDirect3DDevice8::SetPixelShader(&mut ctx, dev, h),
            D3DERR_INVALIDCALL
        );
        assert_eq!(IDirect3DDevice8::SetPixelShader(&mut ctx, dev, 0), S_OK);
        ctx.memory.write::<u32>(A, asm::ps(2, 0));
        assert_eq!(
            IDirect3DDevice8::CreatePixelShader(&mut ctx, dev, A, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(out(&ctx), 0);
    });
}

/// State block tokens: types, recording, apply/capture/delete, token 0; the base vertex index
/// is recorded with the index buffer. Wine: device.c d3d8_device_*StateBlock;
/// tests/stateblock.c test_begin_end_state_block, test_state_management (indices).
#[test]
fn state_blocks() {
    in_own_process(concat!(module_path!(), "::state_blocks"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        let bad = D3DERR_INVALIDCALL;
        assert_eq!(
            IDirect3DDevice8::CreateStateBlock(&mut ctx, dev, 4, OUT),
            bad
        );
        assert_eq!(
            IDirect3DDevice8::CreateStateBlock(&mut ctx, dev, 1, OUT),
            S_OK
        );
        let all = out(&ctx);
        assert_eq!(all, 1);
        assert_eq!(IDirect3DDevice8::ApplyStateBlock(&mut ctx, dev, 0), S_OK);
        assert_eq!(IDirect3DDevice8::CaptureStateBlock(&mut ctx, dev, 0), bad);
        assert_eq!(IDirect3DDevice8::ApplyStateBlock(&mut ctx, dev, 9), bad);

        assert_eq!(
            IDirect3DDevice8::CreateIndexBuffer(&mut ctx, dev, 64, 0, 101, 1, OUT),
            S_OK
        );
        let ib = out(&ctx);
        assert_eq!(IDirect3DDevice8::BeginStateBlock(&mut ctx, dev), S_OK);
        assert_eq!(IDirect3DDevice8::BeginStateBlock(&mut ctx, dev), bad);
        assert_eq!(
            IDirect3DDevice8::CreateStateBlock(&mut ctx, dev, 1, OUT),
            bad
        );
        assert_eq!(IDirect3DDevice8::ApplyStateBlock(&mut ctx, dev, all), bad);
        assert_eq!(IDirect3DDevice8::CaptureStateBlock(&mut ctx, dev, all), bad);
        assert_eq!(IDirect3DDevice8::SetIndices(&mut ctx, dev, ib, 7), S_OK);
        assert_eq!(IDirect3DDevice8::SetRenderState(&mut ctx, dev, 47, 3), S_OK);
        // Recorded, not set.
        assert_eq!(d3d9::lock().base_vertex_index, 0);
        assert_eq!(IDirect3DDevice8::EndStateBlock(&mut ctx, dev, OUT), S_OK);
        let rec = out(&ctx);
        assert_eq!(rec, 2);
        assert_eq!(IDirect3DDevice8::EndStateBlock(&mut ctx, dev, OUT), bad);

        assert_eq!(IDirect3DDevice8::ApplyStateBlock(&mut ctx, dev, rec), S_OK);
        assert_eq!(
            IDirect3DDevice8::GetIndices(&mut ctx, dev, OUT, OUT + 4),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 2]>(OUT), [ib, 7]);
        IDirect3DIndexBuffer8::Release(&mut ctx, ib);
        assert_eq!(
            IDirect3DDevice8::GetRenderState(&mut ctx, dev, 47, OUT),
            S_OK
        );
        assert_eq!(out(&ctx), 3);

        // Capture takes the device's base vertex index into the block.
        assert_eq!(IDirect3DDevice8::SetIndices(&mut ctx, dev, ib, 9), S_OK);
        assert_eq!(
            IDirect3DDevice8::CaptureStateBlock(&mut ctx, dev, rec),
            S_OK
        );
        assert_eq!(IDirect3DDevice8::SetIndices(&mut ctx, dev, 0, 0), S_OK);
        assert_eq!(IDirect3DDevice8::ApplyStateBlock(&mut ctx, dev, rec), S_OK);
        assert_eq!(d3d9::lock().base_vertex_index, 9);

        assert_eq!(IDirect3DDevice8::DeleteStateBlock(&mut ctx, dev, rec), S_OK);
        assert_eq!(IDirect3DDevice8::DeleteStateBlock(&mut ctx, dev, rec), bad);
        assert_eq!(IDirect3DDevice8::ApplyStateBlock(&mut ctx, dev, rec), bad);
        // The freed handle is the next one handed out.
        assert_eq!(
            IDirect3DDevice8::CreateStateBlock(&mut ctx, dev, 2, OUT),
            S_OK
        );
        assert_eq!(out(&ctx), rec);
        assert_eq!(IDirect3DDevice8::DeleteStateBlock(&mut ctx, dev, all), S_OK);
    });
}

/// A d3d8 state block token holds no reference on the device, and the device's last Release
/// drops its IDirect3D8 (Wine: tests/device.c test_begin_end_state_block, visual.c
/// release_test_context: "Device has %lu references left", "D3D object has %lu references
/// left"); SetVertexShader(0) binds FVF 0's declaration, so a captured block restores it
/// (stateblock.c resource_check_data, chain stage 3).
#[test]
fn state_block_and_device_lifetimes() {
    in_own_process(
        concat!(module_path!(), "::state_block_and_device_lifetimes"),
        || {
            let mut ctx = setup();
            let (d3d, dev) = device(&mut ctx);
            let (decl, code) = vs_decl_and_code();
            write_words(&mut ctx, A, &decl);
            write_words(&mut ctx, A + 0x100, &code);
            assert_eq!(
                IDirect3DDevice8::CreateVertexShader(&mut ctx, dev, A, A + 0x100, OUT, 0),
                S_OK
            );
            let vs = out(&ctx);

            // Recorded: SetVertexShader(vs). Captured: the device's FVF 0. Applied: FVF 0 again.
            assert_eq!(IDirect3DDevice8::SetVertexShader(&mut ctx, dev, 0), S_OK);
            assert_eq!(IDirect3DDevice8::BeginStateBlock(&mut ctx, dev), S_OK);
            assert_eq!(IDirect3DDevice8::SetVertexShader(&mut ctx, dev, vs), S_OK);
            assert_eq!(IDirect3DDevice8::EndStateBlock(&mut ctx, dev, OUT), S_OK);
            let sb = out(&ctx);
            assert_eq!(IDirect3DDevice8::CaptureStateBlock(&mut ctx, dev, sb), S_OK);
            assert_eq!(IDirect3DDevice8::SetVertexShader(&mut ctx, dev, vs), S_OK);
            assert_eq!(IDirect3DDevice8::GetVertexShader(&mut ctx, dev, OUT), S_OK);
            assert_eq!(out(&ctx), vs);
            assert_eq!(IDirect3DDevice8::ApplyStateBlock(&mut ctx, dev, sb), S_OK);
            assert_eq!(IDirect3DDevice8::GetVertexShader(&mut ctx, dev, OUT), S_OK);
            assert_eq!(out(&ctx), 0);

            // Two state blocks left undeleted hold no device references.
            assert_eq!(
                IDirect3DDevice8::CreateStateBlock(&mut ctx, dev, 1, OUT),
                S_OK
            );
            assert_eq!(IDirect3DDevice8::AddRef(&mut ctx, dev), 2);
            assert_eq!(IDirect3DDevice8::Release(&mut ctx, dev), 1);
            // The IDirect3D8: the program's reference and the device's.
            assert_eq!(IDirect3D8::AddRef(&mut ctx, d3d), 3);
            assert_eq!(IDirect3D8::Release(&mut ctx, d3d), 2);
            assert_eq!(IDirect3DDevice8::Release(&mut ctx, dev), 0);
            assert!(!d3d9::lock().objects.contains_key(&dev));
            assert_eq!(IDirect3D8::Release(&mut ctx, d3d), 0);
            assert!(!d3d9::lock().objects.contains_key(&d3d));
        },
    );
}

/// What CreateAdditionalSwapChain and Reset write back is what was passed (a 0 size stays 0),
/// with at least one back buffer (Wine: tests/device.c test_swapchain, test_reset:
/// "Got unexpected BackBufferWidth"); DrawIndexedPrimitiveUP leaves base vertex index 0
/// (test_draw_indexed: "Unexpected base vertex index").
#[test]
fn write_back_and_draw_up() {
    in_own_process(concat!(module_path!(), "::write_back_and_draw_up"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        let mut p = present_params();
        (p[0], p[1], p[3]) = (0, 0, 0);
        ctx.memory.write(A, p);
        assert_eq!(
            IDirect3DDevice8::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT),
            S_OK
        );
        let back: [u32; 13] = ctx.memory.read(A);
        assert_eq!(
            (back[0], back[1], back[2], back[3]),
            (0, 0, D3DFMT_X8R8G8B8, 1)
        );
        let sc = out(&ctx);
        IDirect3DSwapChain8::Release(&mut ctx, sc);
        ctx.memory.write(A, p);
        assert_eq!(IDirect3DDevice8::Reset(&mut ctx, dev, A), S_OK);
        let back: [u32; 13] = ctx.memory.read(A);
        assert_eq!((back[0], back[1], back[3]), (0, 0, 1));

        assert_eq!(
            IDirect3DDevice8::CreateIndexBuffer(&mut ctx, dev, 64, 0, 101, 1, OUT),
            S_OK
        );
        let ib = out(&ctx);
        assert_eq!(IDirect3DDevice8::SetIndices(&mut ctx, dev, ib, 1), S_OK);
        assert_eq!(IDirect3DDevice8::SetVertexShader(&mut ctx, dev, 0x42), S_OK);
        ctx.memory.write::<[u16; 3]>(A + 0x100, [0, 1, 2]);
        assert_eq!(
            IDirect3DDevice8::DrawIndexedPrimitiveUP(
                &mut ctx,
                dev,
                4,
                0,
                3,
                1,
                A + 0x100,
                101,
                A,
                16
            ),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::GetIndices(&mut ctx, dev, OUT, OUT + 4),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 2]>(OUT), [0, 0]);
        IDirect3DIndexBuffer8::Release(&mut ctx, ib);
    });
}

/// SetStreamSource without an offset (a NULL buffer keeps the stride), 16 streams; SetIndices'
/// base vertex index. Wine: device.c d3d8_device_SetStreamSource, GetStreamSource, SetIndices.
#[test]
fn streams_and_indices() {
    in_own_process(concat!(module_path!(), "::streams_and_indices"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        assert_eq!(
            IDirect3DDevice8::CreateVertexBuffer(&mut ctx, dev, 64, 0, 0, 1, OUT),
            S_OK
        );
        let vb = out(&ctx);
        assert_eq!(
            IDirect3DDevice8::SetStreamSource(&mut ctx, dev, 0, vb, 32),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::SetStreamSource(&mut ctx, dev, 16, vb, 32),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            IDirect3DDevice8::GetStreamSource(&mut ctx, dev, 0, OUT, OUT + 4),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 2]>(OUT), [vb, 32]);
        IDirect3DVertexBuffer8::Release(&mut ctx, vb);
        assert_eq!(
            IDirect3DDevice8::SetStreamSource(&mut ctx, dev, 0, 0, 0),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::GetStreamSource(&mut ctx, dev, 0, OUT, OUT + 4),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 2]>(OUT), [0, 32]);
        assert_eq!(
            IDirect3DDevice8::GetStreamSource(&mut ctx, dev, 0, 0, OUT + 4),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            IDirect3DDevice8::GetIndices(&mut ctx, dev, OUT, OUT + 4),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 2]>(OUT), [0, 0]);
        // No index buffer: nothing drawn, D3D_OK.
        assert_eq!(
            IDirect3DDevice8::DrawIndexedPrimitive(&mut ctx, dev, 4, 0, 3, 0, 1),
            S_OK
        );
    });
}

/// D3DCAPS8 from both GetDeviceCaps (include/d3d8caps.h's layout, 212 bytes): shader versions
/// clamped to 1.1 and 1.4, the fields between them copied, nothing past MaxPixelShaderValue.
#[test]
fn caps_and_adapter() {
    in_own_process(concat!(module_path!(), "::caps_and_adapter"), || {
        let mut ctx = setup();
        let (d3d, dev) = device(&mut ctx);
        let check = |ctx: &Context| {
            let word = |i: usize| ctx.memory.read::<u32>(A + 4 * i as u32);
            assert_eq!(translate::CAPS8_SIZE, 212);
            assert_eq!(word(caps::VERTEX_SHADER_VERSION), 0xfffe_0101);
            assert_eq!(word(caps::PIXEL_SHADER_VERSION), 0xffff_0104);
            assert_eq!(word(caps::MAX_VERTEX_SHADER_CONST), 256);
            assert_eq!(word(caps::MAX_STREAM_STRIDE), 255);
            assert_eq!(word(caps::STENCIL_CAPS) & 0x100, 0, "no TWOSIDED");
            assert_eq!(word(caps::VERTEX_PROCESSING_CAPS) & !0xfb, 0);
            assert_eq!(word(caps::CAPS3) & !0x8000_003f, 0);
            assert_eq!(word(caps::SRC_BLEND_CAPS), 0x1fff);
            assert_ne!(word(caps::RASTER_CAPS) & 0x4000, 0, "ZBIAS");
            assert_eq!(f32::from_bits(word(caps::MAX_PIXEL_SHADER_VALUE)), 65504.0);
            // Nothing past D3DCAPS8 is written.
            assert_eq!(
                ctx.memory.read::<u32>(A + translate::CAPS8_SIZE as u32),
                0x5a5a_5a5a
            );
        };
        ctx.memory
            .write::<u32>(A + translate::CAPS8_SIZE as u32, 0x5a5a_5a5a);
        assert_eq!(IDirect3DDevice8::GetDeviceCaps(&mut ctx, dev, A), S_OK);
        check(&ctx);
        assert_eq!(IDirect3D8::GetDeviceCaps(&mut ctx, d3d, 0, 1, A), S_OK);
        check(&ctx);
        assert_eq!(
            IDirect3DDevice8::GetDeviceCaps(&mut ctx, dev, 0),
            D3DERR_INVALIDCALL
        );

        // Every format's modes, one after another.
        let n = IDirect3D8::GetAdapterModeCount(&mut ctx, d3d, 0);
        assert_eq!(n, 2 * d3d9::MODES.len() as u32);
        assert_eq!(IDirect3D8::EnumAdapterModes(&mut ctx, d3d, 0, 0, A), S_OK);
        assert_eq!(ctx.memory.read::<u32>(A + 12), D3DFMT_X8R8G8B8);
        assert_eq!(
            IDirect3D8::EnumAdapterModes(&mut ctx, d3d, 0, n - 1, A),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(A + 12), D3DFMT_R5G6B5);
        assert_eq!(
            IDirect3D8::EnumAdapterModes(&mut ctx, d3d, 0, n, A),
            D3DERR_INVALIDCALL
        );

        // D3DADAPTER_IDENTIFIER8: no DeviceName; VendorId after the two strings and the version.
        ctx.memory.write::<u32>(A + 1068, 0x5a5a_5a5a);
        assert_eq!(
            IDirect3D8::GetAdapterIdentifier(&mut ctx, d3d, 0, 0, A),
            S_OK
        );
        assert_ne!(ctx.memory.read::<u32>(A + 1032), 0);
        assert_eq!(ctx.memory.read::<u32>(A + 1068), 0x5a5a_5a5a);
    });
}

/// Surfaces: GetDesc with Size, CreateImageSurface in system memory, LockRect's rectangle
/// checks. Wine: surface.c d3d8_surface_GetDesc, d3d8_surface_LockRect; tests/device.c
/// test_lockrect_invalid.
#[test]
fn surfaces() {
    in_own_process(concat!(module_path!(), "::surfaces"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        assert_eq!(
            IDirect3DDevice8::CreateImageSurface(&mut ctx, dev, 8, 4, D3DFMT_A8R8G8B8, OUT),
            S_OK
        );
        let s = out(&ctx);
        assert_eq!(vtable(&ctx, s), VT_SURFACE);
        assert_eq!(IDirect3DSurface8::GetDesc(&mut ctx, s, A), S_OK);
        assert_eq!(
            ctx.memory.read::<[u32; 8]>(A),
            [D3DFMT_A8R8G8B8, 1, 0, D3DPOOL_SYSTEMMEM, 128, 0, 8, 4]
        );
        for rect in [[-1, 0, 4, 4], [0, 0, 9, 4], [2, 2, 2, 3], [0, 0, 4, 5]] {
            ctx.memory.write::<[i32; 4]>(A + 0x40, rect);
            ctx.memory.write::<[u32; 2]>(OUT, [1, 1]);
            assert_eq!(
                IDirect3DSurface8::LockRect(&mut ctx, s, OUT, A + 0x40, 0),
                D3DERR_INVALIDCALL,
                "{rect:?}"
            );
            assert_eq!(ctx.memory.read::<[u32; 2]>(OUT), [0, 0]);
        }
        ctx.memory.write::<[i32; 4]>(A + 0x40, [2, 1, 4, 3]);
        assert_eq!(
            IDirect3DSurface8::LockRect(&mut ctx, s, OUT, A + 0x40, 0),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(OUT), 32);
        assert_eq!(IDirect3DSurface8::UnlockRect(&mut ctx, s), S_OK);
        // A texture level's: Size, and the level's size.
        assert_eq!(
            IDirect3DDevice8::CreateTexture(&mut ctx, dev, 8, 8, 2, 0, D3DFMT_A8R8G8B8, 1, OUT),
            S_OK
        );
        let t = out(&ctx);
        assert_eq!(IDirect3DTexture8::GetLevelDesc(&mut ctx, t, 1, A), S_OK);
        assert_eq!(ctx.memory.read::<[u32; 8]>(A)[4..], [64, 0, 4, 4]);
        assert_eq!(
            IDirect3DTexture8::GetLevelDesc(&mut ctx, t, 2, A),
            D3DERR_INVALIDCALL
        );
        assert_eq!(IDirect3DTexture8::LockRect(&mut ctx, t, 0, OUT, 0, 0), S_OK);
        assert_eq!(IDirect3DTexture8::UnlockRect(&mut ctx, t, 0), S_OK);
        assert_eq!(
            IDirect3DTexture8::LockRect(&mut ctx, t, 5, OUT, 0, 0),
            D3DERR_INVALIDCALL
        );
    });
}

/// CopyRects between system-memory surfaces: rects to points, rects to the origin, the whole
/// surface; Wine's refusals (formats differ, depth stencil), and rectangles outside either
/// surface, which copy nothing and still answer D3D_OK. Wine: dlls/d3d8/device.c
/// d3d8_device_CopyRects (no Wine test calls it with rects outside a surface: the expected
/// values are that function's: D3DERR_INVALIDCALL for the refusals, D3D_OK otherwise).
#[test]
fn copy_rects_between_surfaces() {
    in_own_process(
        concat!(module_path!(), "::copy_rects_between_surfaces"),
        || {
            let mut ctx = setup();
            let (_, dev) = device(&mut ctx);
            let image = |ctx: &mut Context, f: u32| {
                assert_eq!(
                    IDirect3DDevice8::CreateImageSurface(ctx, dev, 8, 8, f, OUT),
                    S_OK
                );
                out(ctx)
            };
            let (src, dst) = (
                image(&mut ctx, D3DFMT_A8R8G8B8),
                image(&mut ctx, D3DFMT_A8R8G8B8),
            );
            let other = image(&mut ctx, D3DFMT_R5G6B5);
            let bits = |ctx: &mut Context, s: u32| {
                assert_eq!(IDirect3DSurface8::LockRect(ctx, s, OUT, 0, 0), S_OK);
                let b = ctx.memory.read::<u32>(OUT + 4);
                IDirect3DSurface8::UnlockRect(ctx, s);
                b
            };
            let (sb, db) = (bits(&mut ctx, src), bits(&mut ctx, dst));
            for i in 0..64 {
                ctx.memory.write::<u32>(sb + 4 * i, i);
            }
            // (1,1)-(3,3) to (4,5).
            ctx.memory.write::<[i32; 4]>(A, [1, 1, 3, 3]);
            ctx.memory.write::<[i32; 2]>(A + 16, [4, 5]);
            assert_eq!(
                IDirect3DDevice8::CopyRects(&mut ctx, dev, src, A, 1, dst, A + 16),
                S_OK
            );
            let px =
                |ctx: &Context, b: u32, x: u32, y: u32| ctx.memory.read::<u32>(b + 4 * (8 * y + x));
            assert_eq!(
                [
                    px(&ctx, db, 4, 5),
                    px(&ctx, db, 5, 5),
                    px(&ctx, db, 4, 6),
                    px(&ctx, db, 5, 6)
                ],
                [9, 10, 17, 18]
            );
            assert_eq!(px(&ctx, db, 3, 5), 0);
            assert_eq!(px(&ctx, db, 6, 5), 0);
            // No points: to the origin.
            assert_eq!(
                IDirect3DDevice8::CopyRects(&mut ctx, dev, src, A, 1, dst, 0),
                S_OK
            );
            assert_eq!(px(&ctx, db, 0, 0), 9);
            // Nothing given: everything.
            assert_eq!(
                IDirect3DDevice8::CopyRects(&mut ctx, dev, src, 0, 0, dst, 0),
                S_OK
            );
            assert_eq!(px(&ctx, db, 7, 7), 63);
            let bad = D3DERR_INVALIDCALL;
            assert_eq!(
                IDirect3DDevice8::CopyRects(&mut ctx, dev, src, 0, 0, other, 0),
                bad
            );
            ctx.memory.write::<[i32; 2]>(A + 16, [7, 7]);
            let before = px(&ctx, db, 7, 7);
            assert_eq!(
                IDirect3DDevice8::CopyRects(&mut ctx, dev, src, A, 1, dst, A + 16),
                S_OK
            );
            assert_eq!(
                px(&ctx, db, 7, 7),
                before,
                "outside the destination: nothing copied"
            );
            ctx.memory.write::<[i32; 4]>(A, [4, 4, 9, 5]);
            let before = px(&ctx, db, 0, 0);
            assert_eq!(
                IDirect3DDevice8::CopyRects(&mut ctx, dev, src, A, 1, dst, 0),
                S_OK
            );
            assert_eq!(
                px(&ctx, db, 0, 0),
                before,
                "outside the source: nothing copied"
            );
            assert_eq!(
                IDirect3DDevice8::GetDepthStencilSurface(&mut ctx, dev, OUT),
                S_OK
            );
            let ds = out(&ctx);
            assert_eq!(
                IDirect3DDevice8::CopyRects(&mut ctx, dev, ds, 0, 0, dst, 0),
                bad
            );
        },
    );
}

/// SetRenderTarget: a depth stencil smaller than the target is refused; NULL keeps the target.
/// SetViewport inside the render target. Wine: device.c d3d8_device_SetRenderTarget,
/// d3d8_device_SetViewport; tests/device.c test_set_rt_vp_scissor, test_depth_stencil_size.
#[test]
fn render_target_and_viewport() {
    in_own_process(
        concat!(module_path!(), "::render_target_and_viewport"),
        || {
            let mut ctx = setup();
            let (_, dev) = device(&mut ctx);
            assert_eq!(
                IDirect3DDevice8::CreateDepthStencilSurface(
                    &mut ctx,
                    dev,
                    W / 2,
                    H / 2,
                    D3DFMT_D24S8,
                    0,
                    OUT
                ),
                S_OK
            );
            let small = out(&ctx);
            assert_eq!(
                IDirect3DDevice8::SetRenderTarget(&mut ctx, dev, 0, small),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice8::CreateRenderTarget(
                    &mut ctx,
                    dev,
                    W / 2,
                    H / 2,
                    D3DFMT_A8R8G8B8,
                    0,
                    1,
                    OUT
                ),
                S_OK
            );
            let rt = out(&ctx);
            assert_eq!(
                IDirect3DDevice8::SetRenderTarget(&mut ctx, dev, rt, small),
                S_OK
            );
            assert_eq!(IDirect3DDevice8::GetRenderTarget(&mut ctx, dev, OUT), S_OK);
            assert_eq!(out(&ctx), rt);
            IDirect3DSurface8::Release(&mut ctx, rt);
            assert_eq!(IDirect3DDevice8::SetRenderTarget(&mut ctx, dev, 0, 0), S_OK);
            assert_eq!(IDirect3DDevice8::GetRenderTarget(&mut ctx, dev, OUT), S_OK);
            assert_eq!(out(&ctx), rt);
            IDirect3DSurface8::Release(&mut ctx, rt);
            assert_eq!(
                IDirect3DDevice8::GetDepthStencilSurface(&mut ctx, dev, OUT),
                D3DERR_NOTFOUND
            );
            let vp = |ctx: &mut Context, v: [u32; 4]| {
                ctx.memory.write::<[u32; 4]>(A, v);
                ctx.memory.write::<[f32; 2]>(A + 16, [0.0, 1.0]);
                IDirect3DDevice8::SetViewport(ctx, dev, A)
            };
            assert_eq!(vp(&mut ctx, [0, 0, W / 2, H / 2]), S_OK);
            assert_eq!(vp(&mut ctx, [1, 0, W / 2, H / 2]), D3DERR_INVALIDCALL);
            assert_eq!(vp(&mut ctx, [0, 0, W / 2, H / 2 + 1]), D3DERR_INVALIDCALL);
        },
    );
}

/// Reset: d3d8's present parameters, written back; the d3d8 defaults come back.
/// Wine: device.c d3d8_device_Reset; tests/device.c test_reset.
#[test]
fn reset() {
    in_own_process(concat!(module_path!(), "::reset"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        assert_eq!(
            IDirect3DDevice8::SetRenderState(&mut ctx, dev, 164, 0),
            S_OK
        );
        let mut p = present_params();
        (p[0], p[1]) = (8, 8);
        ctx.memory.write(A, p);
        assert_eq!(IDirect3DDevice8::Reset(&mut ctx, dev, A), S_OK);
        assert_eq!(ctx.memory.read::<[u32; 13]>(A), p);
        assert_eq!(
            IDirect3DDevice8::GetRenderState(&mut ctx, dev, 164, OUT),
            S_OK
        );
        assert_eq!(out(&ctx), 1.0f32.to_bits());
        assert_eq!(
            IDirect3DDevice8::GetBackBuffer(&mut ctx, dev, 0, 0, OUT),
            S_OK
        );
        let bb = out(&ctx);
        assert_eq!(IDirect3DSurface8::GetDesc(&mut ctx, bb, A + 0x100), S_OK);
        assert_eq!(ctx.memory.read::<[u32; 2]>(A + 0x100 + 24), [8, 8]);
        p[5] = 0;
        ctx.memory.write(A, p);
        assert_eq!(
            IDirect3DDevice8::Reset(&mut ctx, dev, A),
            D3DERR_INVALIDCALL
        );
    });
}

/// What d3d8 has and this doesn't do answers as Wine's does and is said (faked.rs):
/// N-patches, GetInfo, D3D8GetSWInfo, ResourceManagerDiscardBytes' count, GetFrontBuffer.
#[test]
fn refusals_are_flagged() {
    in_own_process(concat!(module_path!(), "::refusals_are_flagged"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        assert_eq!(
            IDirect3DDevice8::DrawRectPatch(&mut ctx, dev, 1, 0, 0),
            S_OK
        );
        assert_eq!(IDirect3DDevice8::DrawTriPatch(&mut ctx, dev, 1, 0, 0), S_OK);
        assert_eq!(
            IDirect3DDevice8::DeletePatch(&mut ctx, dev, 1),
            D3DERR_INVALIDCALL
        );
        assert!(faked("DrawRectPatch") && faked("DrawTriPatch") && faked("DeletePatch"));
        assert_eq!(IDirect3DDevice8::GetInfo(&mut ctx, dev, 1, A, 4), E_FAIL);
        assert_eq!(IDirect3DDevice8::GetInfo(&mut ctx, dev, 4, A, 4), S_FALSE);
        assert!(faked("GetInfo"));
        assert_eq!(D3D8GetSWInfo(&mut ctx), 0);
        assert!(faked("D3D8GetSWInfo"));
        assert_eq!(
            IDirect3DDevice8::ResourceManagerDiscardBytes(&mut ctx, dev, 0),
            S_OK
        );
        assert!(!faked("ResourceManagerDiscardBytes"));
        assert_eq!(
            IDirect3DDevice8::ResourceManagerDiscardBytes(&mut ctx, dev, 64),
            S_OK
        );
        assert!(faked("ResourceManagerDiscardBytes"));
        assert_eq!(
            IDirect3DDevice8::GetFrontBuffer(&mut ctx, dev, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            IDirect3DDevice8::CreateImageSurface(&mut ctx, dev, W, H, D3DFMT_A8R8G8B8, OUT),
            S_OK
        );
        let s = out(&ctx);
        assert_eq!(IDirect3DDevice8::GetFrontBuffer(&mut ctx, dev, s), S_OK);
        assert!(faked("GetFrontBuffer"));
    });
}
// provenance: wine-data dlls/d3d8/tests/device.c test_validate_vs/test_validate_ps (from line 5037); dlls/d3d8/d3d8_main.c message strings (borderline: see plans/PROVENANCE_INVENTORY.md)

/// ValidateVertexShader/ValidatePixelShader: the version against d3d8's and the caps'; the
/// message only when asked. Wine: d3d8_main.c; tests/device.c test_validate_vs, test_validate_ps.
#[test]
fn validate_shaders() {
    in_own_process(concat!(module_path!(), "::validate_shaders"), || {
        let mut ctx = setup();
        assert_eq!(ValidateVertexShader(&mut ctx, 0, 0, 0, 0, 0), E_FAIL);
        ctx.memory.write::<u32>(A, asm::vs(1, 1));
        assert_eq!(ValidateVertexShader(&mut ctx, A, 0, 0, 0, 0), S_OK);
        ctx.memory.write::<u32>(A, asm::vs(2, 0));
        assert_eq!(ValidateVertexShader(&mut ctx, A, 0, 0, 1, OUT), E_FAIL);
        let msg = ctx.memory.read_str(out(&ctx));
        assert_eq!(msg, "Unsupported shader version.\n");
        ctx.memory.write::<u32>(A, asm::vs(1, 1));
        ctx.memory.write::<u32>(
            A + 0x100 + 4 * caps::VERTEX_SHADER_VERSION as u32,
            asm::vs(1, 0),
        );
        assert_eq!(
            ValidateVertexShader(&mut ctx, A, 0, A + 0x100, 0, OUT),
            E_FAIL
        );
        assert_eq!(ctx.memory.read_str(out(&ctx)), "");

        assert_eq!(ValidatePixelShader(&mut ctx, 0, 0, 0, 0), E_FAIL);
        ctx.memory.write::<u32>(A, asm::ps(1, 4));
        assert_eq!(ValidatePixelShader(&mut ctx, A, 0, 0, 0), S_OK);
        ctx.memory.write::<u32>(
            A + 0x100 + 4 * caps::PIXEL_SHADER_VERSION as u32,
            asm::ps(1, 1),
        );
        assert_eq!(ValidatePixelShader(&mut ctx, A, A + 0x100, 0, 0), E_FAIL);
        ctx.memory.write::<u32>(A, asm::ps(2, 0));
        assert_eq!(ValidatePixelShader(&mut ctx, A, 0, 0, 0), E_FAIL);
    });
}

/// IDirect3D8's remaining methods: one adapter, its display mode, the device checks d3d9 makes,
/// the reference count; RegisterSoftwareDevice is said to be ignored.
/// Wine: dlls/d3d8/directx.c; tests/device.c test_adapter_*, test_refcount.
#[test]
fn d3d_object_methods() {
    in_own_process(concat!(module_path!(), "::d3d_object_methods"), || {
        let mut ctx = setup();
        let d3d = Direct3DCreate8(&mut ctx, 220);
        assert_eq!(IDirect3D8::GetAdapterCount(&mut ctx, d3d), 1);
        assert_eq!(IDirect3D8::GetAdapterDisplayMode(&mut ctx, d3d, 0, A), S_OK);
        assert_ne!(ctx.memory.read::<u32>(A), 0);
        assert_eq!(
            IDirect3D8::CheckDeviceType(&mut ctx, d3d, 0, 1, D3DFMT_X8R8G8B8, D3DFMT_X8R8G8B8, 1),
            S_OK
        );
        assert_eq!(
            IDirect3D8::CheckDeviceFormat(
                &mut ctx,
                d3d,
                0,
                1,
                D3DFMT_X8R8G8B8,
                0,
                3,
                D3DFMT_A8R8G8B8
            ),
            S_OK
        );
        assert_eq!(
            IDirect3D8::CheckDeviceMultiSampleType(&mut ctx, d3d, 0, 1, D3DFMT_X8R8G8B8, 1, 0),
            S_OK
        );
        assert_eq!(
            IDirect3D8::CheckDepthStencilMatch(
                &mut ctx,
                d3d,
                0,
                1,
                D3DFMT_X8R8G8B8,
                D3DFMT_X8R8G8B8,
                D3DFMT_D24S8
            ),
            S_OK
        );
        let _ = IDirect3D8::GetAdapterMonitor(&mut ctx, d3d, 0);
        assert_eq!(IDirect3D8::RegisterSoftwareDevice(&mut ctx, d3d, 0), S_OK);
        assert!(faked("RegisterSoftwareDevice"));
        assert_eq!(IDirect3D8::QueryInterface(&mut ctx, d3d, A, OUT), S_OK);
        assert_eq!(out(&ctx), d3d);
        assert_eq!(IDirect3D8::AddRef(&mut ctx, d3d), 3);
        assert_eq!(IDirect3D8::Release(&mut ctx, d3d), 2);
        assert_eq!(IDirect3D8::Release(&mut ctx, d3d), 1);
        assert_eq!(IDirect3D8::Release(&mut ctx, d3d), 0);
    });
}

/// The device's methods that are d3d9's with d3d8's arguments: they run and keep their state.
/// Wine: dlls/d3d8/device.c (each forwards to wined3d as d3d9's does).
#[test]
fn device_methods() {
    in_own_process(concat!(module_path!(), "::device_methods"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        assert_eq!(
            IDirect3DDevice8::QueryInterface(&mut ctx, dev, A, OUT),
            S_OK
        );
        assert_eq!(out(&ctx), dev);
        assert_eq!(IDirect3DDevice8::AddRef(&mut ctx, dev), 3);
        assert_eq!(IDirect3DDevice8::Release(&mut ctx, dev), 2);
        assert_eq!(IDirect3DDevice8::Release(&mut ctx, dev), 1);
        assert_eq!(IDirect3DDevice8::TestCooperativeLevel(&mut ctx, dev), S_OK);
        assert_ne!(IDirect3DDevice8::GetAvailableTextureMem(&mut ctx, dev), 0);
        assert_eq!(IDirect3DDevice8::GetDisplayMode(&mut ctx, dev, A), S_OK);
        assert_eq!(
            IDirect3DDevice8::GetCreationParameters(&mut ctx, dev, A),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 4]>(A), [0, 1, 0, 0x40]);
        assert_eq!(
            IDirect3DDevice8::SetCursorProperties(&mut ctx, dev, 0, 0, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            IDirect3DDevice8::CreateImageSurface(&mut ctx, dev, 8, 8, D3DFMT_A8R8G8B8, OUT),
            S_OK
        );
        let cursor = out(&ctx);
        assert_eq!(
            IDirect3DDevice8::SetCursorProperties(&mut ctx, dev, 1, 1, cursor),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::SetCursorPosition(&mut ctx, dev, 4, 4, 0),
            0
        );
        let _ = IDirect3DDevice8::ShowCursor(&mut ctx, dev, 1);
        assert_eq!(IDirect3DDevice8::GetRasterStatus(&mut ctx, dev, A), S_OK);

        // An additional swap chain: windowed only; its methods are d3d8's.
        let mut p = present_params();
        p[7] = 0;
        ctx.memory.write(A, p);
        assert_eq!(
            IDirect3DDevice8::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT),
            D3DERR_INVALIDCALL
        );
        ctx.memory.write(A, present_params());
        assert_eq!(
            IDirect3DDevice8::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT),
            S_OK
        );
        let sc = out(&ctx);
        assert_eq!(vtable(&ctx, sc), VT_SWAPCHAIN);
        assert_eq!(
            IDirect3DSwapChain8::QueryInterface(&mut ctx, sc, A, OUT),
            S_OK
        );
        assert_eq!(IDirect3DSwapChain8::AddRef(&mut ctx, sc), 3);
        IDirect3DSwapChain8::Release(&mut ctx, sc);
        IDirect3DSwapChain8::Release(&mut ctx, sc);
        assert_eq!(
            IDirect3DSwapChain8::GetBackBuffer(&mut ctx, sc, 0, 0, OUT),
            S_OK
        );
        assert_eq!(vtable(&ctx, out(&ctx)), VT_SURFACE);
        let o = out(&ctx);
        IDirect3DSurface8::Release(&mut ctx, o);
        assert_eq!(IDirect3DSwapChain8::Present(&mut ctx, sc, 0, 0, 0, 0), S_OK);
        assert_eq!(IDirect3DSwapChain8::Release(&mut ctx, sc), 0);

        // Gamma.
        let ramp = A + 0x100;
        for i in 0..768u32 {
            ctx.memory.write::<u16>(ramp + 2 * i, (i * 85) as u16);
        }
        assert_eq!(IDirect3DDevice8::SetGammaRamp(&mut ctx, dev, 0, ramp), 0);
        assert_eq!(IDirect3DDevice8::GetGammaRamp(&mut ctx, dev, A + 0x800), 0);

        // Scene, clear, transforms, viewport, material, lights, clip planes and status.
        assert_eq!(IDirect3DDevice8::BeginScene(&mut ctx, dev), S_OK);
        assert_eq!(
            IDirect3DDevice8::Clear(&mut ctx, dev, 1, 0, 1, 0xff00_00ff, 1.0, 0),
            S_OK
        );
        let m: [f32; 16] = std::array::from_fn(|i| if i % 5 == 0 { 2.0 } else { 0.0 });
        ctx.memory.write(A, m);
        assert_eq!(IDirect3DDevice8::SetTransform(&mut ctx, dev, 256, A), S_OK);
        assert_eq!(
            IDirect3DDevice8::MultiplyTransform(&mut ctx, dev, 256, A),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::GetTransform(&mut ctx, dev, 256, A + 0x100),
            S_OK
        );
        // 2I set, times 2I: 4I.
        assert_eq!(ctx.memory.read::<f32>(A + 0x100), 4.0);
        assert_eq!(IDirect3DDevice8::GetViewport(&mut ctx, dev, A), S_OK);
        assert_eq!(ctx.memory.read::<[u32; 4]>(A), [0, 0, W, H]);
        let mat: [f32; 17] = std::array::from_fn(|i| i as f32);
        ctx.memory.write(A, mat);
        assert_eq!(IDirect3DDevice8::SetMaterial(&mut ctx, dev, A), S_OK);
        assert_eq!(
            IDirect3DDevice8::GetMaterial(&mut ctx, dev, A + 0x100),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[f32; 17]>(A + 0x100), mat);
        let mut light = [0u32; 26];
        light[0] = 3; // D3DLIGHT_DIRECTIONAL
        ctx.memory.write(A, light);
        assert_eq!(IDirect3DDevice8::SetLight(&mut ctx, dev, 0, A), S_OK);
        assert_eq!(
            IDirect3DDevice8::GetLight(&mut ctx, dev, 0, A + 0x100),
            S_OK
        );
        assert_eq!(ctx.memory.read::<u32>(A + 0x100), 3);
        assert_eq!(IDirect3DDevice8::LightEnable(&mut ctx, dev, 0, 1), S_OK);
        assert_eq!(
            IDirect3DDevice8::GetLightEnable(&mut ctx, dev, 0, OUT),
            S_OK
        );
        assert_ne!(out(&ctx), 0);
        ctx.memory.write::<[f32; 4]>(A, [1.0, 0.0, 0.0, 0.5]);
        assert_eq!(IDirect3DDevice8::SetClipPlane(&mut ctx, dev, 0, A), S_OK);
        assert_eq!(
            IDirect3DDevice8::GetClipPlane(&mut ctx, dev, 0, A + 0x100),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[f32; 4]>(A + 0x100), [1.0, 0.0, 0.0, 0.5]);
        ctx.memory.write::<[u32; 2]>(A, [0, 0]);
        assert_eq!(IDirect3DDevice8::SetClipStatus(&mut ctx, dev, A), S_OK);
        assert_eq!(
            IDirect3DDevice8::GetClipStatus(&mut ctx, dev, A + 0x100),
            S_OK
        );

        // Textures and palettes.
        assert_eq!(
            IDirect3DDevice8::CreateTexture(
                &mut ctx,
                dev,
                4,
                4,
                1,
                0,
                D3DFMT_A8R8G8B8,
                D3DPOOL_SYSTEMMEM,
                OUT
            ),
            S_OK
        );
        let sys = out(&ctx);
        assert_eq!(
            IDirect3DDevice8::CreateTexture(&mut ctx, dev, 4, 4, 1, 0, D3DFMT_A8R8G8B8, 0, OUT),
            S_OK
        );
        let def = out(&ctx);
        assert_eq!(
            IDirect3DDevice8::CreateTexture(
                &mut ctx,
                dev,
                4,
                4,
                1,
                0,
                D3DFMT_A8R8G8B8,
                D3DPOOL_MANAGED,
                OUT
            ),
            S_OK
        );
        let managed = out(&ctx);
        assert_eq!(
            IDirect3DDevice8::UpdateTexture(&mut ctx, dev, sys, def),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::UpdateTexture(&mut ctx, dev, managed, def),
            D3DERR_INVALIDCALL
        );
        assert_eq!(IDirect3DDevice8::SetTexture(&mut ctx, dev, 0, def), S_OK);
        assert_eq!(IDirect3DDevice8::GetTexture(&mut ctx, dev, 0, OUT), S_OK);
        assert_eq!(out(&ctx), def);
        IDirect3DTexture8::Release(&mut ctx, def);
        assert_eq!(IDirect3DDevice8::GetTexture(&mut ctx, dev, 20, OUT), S_OK);
        assert_eq!(out(&ctx), 0);
        assert_eq!(
            IDirect3DDevice8::GetTexture(&mut ctx, dev, 0, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(IDirect3DDevice8::ValidateDevice(&mut ctx, dev, OUT), S_OK);
        for i in 0..256u32 {
            ctx.memory.write::<u32>(A + 4 * i, 0xff00_0000 | i);
        }
        assert_eq!(
            IDirect3DDevice8::SetPaletteEntries(&mut ctx, dev, 0, A),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::SetCurrentTexturePalette(&mut ctx, dev, 0),
            S_OK
        );
        let _ = IDirect3DDevice8::GetPaletteEntries(&mut ctx, dev, 0, A + 0x400);
        let _ = IDirect3DDevice8::GetCurrentTexturePalette(&mut ctx, dev, OUT);

        // Drawing from memory and from a vertex buffer.
        assert_eq!(IDirect3DDevice8::SetVertexShader(&mut ctx, dev, 0x42), S_OK); // XYZ | DIFFUSE
        let verts: [[u32; 4]; 3] = [
            [0; 4],
            [0x3f80_0000, 0, 0, 0xffff_ffff],
            [0, 0x3f80_0000, 0, 0xffff_ffff],
        ];
        ctx.memory.write(A, verts);
        assert_eq!(
            IDirect3DDevice8::DrawPrimitiveUP(&mut ctx, dev, 4, 1, A, 16),
            S_OK
        );
        ctx.memory.write::<[u16; 3]>(A + 0x100, [0, 1, 2]);
        assert_eq!(
            IDirect3DDevice8::DrawIndexedPrimitiveUP(
                &mut ctx,
                dev,
                4,
                0,
                3,
                1,
                A + 0x100,
                101,
                A,
                16
            ),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::CreateVertexBuffer(&mut ctx, dev, 48, 0, 0x42, 0, OUT),
            S_OK
        );
        let vb = out(&ctx);
        assert_eq!(
            IDirect3DDevice8::SetStreamSource(&mut ctx, dev, 0, vb, 16),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::DrawPrimitive(&mut ctx, dev, 4, 0, 1),
            S_OK
        );
        assert_eq!(
            IDirect3DDevice8::CreateVertexBuffer(
                &mut ctx,
                dev,
                48,
                0,
                0x42,
                D3DPOOL_SYSTEMMEM,
                OUT
            ),
            S_OK
        );
        let dst = out(&ctx);
        let _ = IDirect3DDevice8::ProcessVertices(&mut ctx, dev, 0, 0, 3, dst, 0);
        assert_eq!(IDirect3DDevice8::EndScene(&mut ctx, dev), S_OK);
        assert_eq!(IDirect3DDevice8::Present(&mut ctx, dev, 0, 0, 0, 0), S_OK);
    });
}

/// Every resource interface's methods: reference counts, the device, private data, priority,
/// type, LOD, level descriptions and locks, dirty regions; volumes' LockBox and Size.
/// Wine: dlls/d3d8/buffer.c, surface.c, volume.c, texture.c; tests/device.c test_private_data,
/// test_resource_priority, test_lod, test_volume_*.
#[test]
fn resource_methods() {
    in_own_process(concat!(module_path!(), "::resource_methods"), || {
        let mut ctx = setup();
        let (_, dev) = device(&mut ctx);
        let guid = A + 0x300;
        ctx.memory
            .write::<[u32; 4]>(guid, [0x1234_5678, 0x9abc, 0xdef0, 0x1122_3344]);
        ctx.memory.write::<u32>(A + 0x310, 0xcafe);
        // The IUnknown, device, private data and type methods of one resource of each interface.
        macro_rules! common {
            ($iface:ident, $obj:expr) => {{
                let o = $obj;
                assert_eq!(
                    $iface::QueryInterface(&mut ctx, o, A, OUT),
                    S_OK,
                    stringify!($iface)
                );
                let n = $iface::AddRef(&mut ctx, o);
                assert!(n >= 2, "{} AddRef {n}", stringify!($iface));
                $iface::Release(&mut ctx, o);
                $iface::Release(&mut ctx, o);
                assert_eq!($iface::GetDevice(&mut ctx, o, OUT), S_OK);
                assert_eq!(out(&ctx), dev);
                IDirect3DDevice8::Release(&mut ctx, dev);
                assert_eq!(
                    $iface::SetPrivateData(&mut ctx, o, guid, A + 0x310, 4, 0),
                    S_OK
                );
                ctx.memory.write::<u32>(OUT + 4, 4);
                assert_eq!(
                    $iface::GetPrivateData(&mut ctx, o, guid, OUT, OUT + 4),
                    S_OK
                );
                assert_eq!(out(&ctx), 0xcafe);
                assert_eq!($iface::FreePrivateData(&mut ctx, o, guid), S_OK);
                assert_eq!($iface::FreePrivateData(&mut ctx, o, guid), D3DERR_NOTFOUND);
            }};
        }
        macro_rules! resource {
            ($iface:ident, $obj:expr, $rtype:expr) => {{
                let o = $obj;
                common!($iface, o);
                assert_eq!($iface::GetType(&mut ctx, o), $rtype);
                let _ = $iface::SetPriority(&mut ctx, o, 3);
                let _ = $iface::GetPriority(&mut ctx, o);
                assert_eq!($iface::PreLoad(&mut ctx, o), 0);
            }};
        }

        // Buffers: Lock/Unlock/GetDesc (D3DVERTEXBUFFER_DESC is the same in d3d9).
        assert_eq!(
            IDirect3DDevice8::CreateVertexBuffer(&mut ctx, dev, 64, 0, 0x42, 0, OUT),
            S_OK
        );
        let vb = out(&ctx);
        resource!(IDirect3DVertexBuffer8, vb, 6);
        assert_eq!(
            IDirect3DVertexBuffer8::Lock(&mut ctx, vb, 16, 16, OUT, 0),
            S_OK
        );
        assert_ne!(out(&ctx), 0);
        assert_eq!(IDirect3DVertexBuffer8::Unlock(&mut ctx, vb), S_OK);
        assert_eq!(IDirect3DVertexBuffer8::GetDesc(&mut ctx, vb, A), S_OK);
        assert_eq!(ctx.memory.read::<u32>(A + 20), 0x42); // FVF
        assert_eq!(
            IDirect3DDevice8::CreateIndexBuffer(&mut ctx, dev, 64, 0, 101, 0, OUT),
            S_OK
        );
        let ib = out(&ctx);
        resource!(IDirect3DIndexBuffer8, ib, 7);
        assert_eq!(
            IDirect3DIndexBuffer8::Lock(&mut ctx, ib, 0, 0, OUT, 0),
            S_OK
        );
        assert_eq!(IDirect3DIndexBuffer8::Unlock(&mut ctx, ib), S_OK);
        assert_eq!(IDirect3DIndexBuffer8::GetDesc(&mut ctx, ib, A), S_OK);
        assert_eq!(ctx.memory.read::<u32>(A), 101);

        // A texture and its level surface.
        assert_eq!(
            IDirect3DDevice8::CreateTexture(
                &mut ctx,
                dev,
                8,
                8,
                2,
                0,
                D3DFMT_A8R8G8B8,
                D3DPOOL_MANAGED,
                OUT
            ),
            S_OK
        );
        let t = out(&ctx);
        resource!(IDirect3DTexture8, t, 3);
        let _ = IDirect3DTexture8::SetLOD(&mut ctx, t, 1);
        let _ = IDirect3DTexture8::GetLOD(&mut ctx, t);
        assert_eq!(IDirect3DTexture8::AddDirtyRect(&mut ctx, t, 0), S_OK);
        assert_eq!(
            IDirect3DTexture8::GetSurfaceLevel(&mut ctx, t, 0, OUT),
            S_OK
        );
        let level = out(&ctx);
        common!(IDirect3DSurface8, level);
        assert_eq!(
            IDirect3DSurface8::GetContainer(&mut ctx, level, A, OUT),
            S_OK
        );
        assert_eq!(out(&ctx), t);
        IDirect3DTexture8::Release(&mut ctx, t);
        IDirect3DSurface8::Release(&mut ctx, level);

        // A cube texture.
        assert_eq!(
            IDirect3DDevice8::CreateCubeTexture(
                &mut ctx,
                dev,
                4,
                1,
                0,
                D3DFMT_A8R8G8B8,
                D3DPOOL_MANAGED,
                OUT
            ),
            S_OK
        );
        let c = out(&ctx);
        resource!(IDirect3DCubeTexture8, c, 5);
        let _ = IDirect3DCubeTexture8::SetLOD(&mut ctx, c, 0);
        let _ = IDirect3DCubeTexture8::GetLOD(&mut ctx, c);
        assert_eq!(IDirect3DCubeTexture8::GetLevelCount(&mut ctx, c), 1);
        assert_eq!(IDirect3DCubeTexture8::GetLevelDesc(&mut ctx, c, 0, A), S_OK);
        assert_eq!(ctx.memory.read::<[u32; 8]>(A)[4..], [64, 0, 4, 4]);
        assert_eq!(
            IDirect3DCubeTexture8::GetCubeMapSurface(&mut ctx, c, 2, 0, OUT),
            S_OK
        );
        assert_eq!(vtable(&ctx, out(&ctx)), VT_SURFACE);
        let o = out(&ctx);
        IDirect3DSurface8::Release(&mut ctx, o);
        assert_eq!(
            IDirect3DCubeTexture8::LockRect(&mut ctx, c, 2, 0, OUT, 0, 0),
            S_OK
        );
        assert_eq!(IDirect3DCubeTexture8::UnlockRect(&mut ctx, c, 2, 0), S_OK);
        assert_eq!(IDirect3DCubeTexture8::AddDirtyRect(&mut ctx, c, 2, 0), S_OK);
        assert_eq!(IDirect3DCubeTexture8::Release(&mut ctx, c), 0);

        // A volume texture and its volume.
        assert_eq!(
            IDirect3DDevice8::CreateVolumeTexture(
                &mut ctx,
                dev,
                4,
                4,
                2,
                1,
                0,
                D3DFMT_A8R8G8B8,
                D3DPOOL_MANAGED,
                OUT
            ),
            S_OK
        );
        let v = out(&ctx);
        resource!(IDirect3DVolumeTexture8, v, 4);
        let _ = IDirect3DVolumeTexture8::SetLOD(&mut ctx, v, 0);
        let _ = IDirect3DVolumeTexture8::GetLOD(&mut ctx, v);
        assert_eq!(IDirect3DVolumeTexture8::GetLevelCount(&mut ctx, v), 1);
        assert_eq!(
            IDirect3DVolumeTexture8::GetLevelDesc(&mut ctx, v, 0, A),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 8]>(A)[4..], [128, 4, 4, 2]);
        assert_eq!(
            IDirect3DVolumeTexture8::GetLevelDesc(&mut ctx, v, 1, A),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            IDirect3DVolumeTexture8::LockBox(&mut ctx, v, 0, A, 0, 0),
            S_OK
        );
        assert_eq!(ctx.memory.read::<[u32; 2]>(A), [16, 64]);
        assert_eq!(IDirect3DVolumeTexture8::UnlockBox(&mut ctx, v, 0), S_OK);
        assert_eq!(IDirect3DVolumeTexture8::AddDirtyBox(&mut ctx, v, 0), S_OK);
        assert_eq!(
            IDirect3DVolumeTexture8::GetVolumeLevel(&mut ctx, v, 0, OUT),
            S_OK
        );
        let vol = out(&ctx);
        common!(IDirect3DVolume8, vol);
        assert_eq!(IDirect3DVolume8::GetContainer(&mut ctx, vol, A, OUT), S_OK);
        assert_eq!(out(&ctx), v);
        IDirect3DVolumeTexture8::Release(&mut ctx, v);
        assert_eq!(IDirect3DVolume8::GetDesc(&mut ctx, vol, A), S_OK);
        assert_eq!(ctx.memory.read::<[u32; 8]>(A)[4..], [128, 4, 4, 2]);
        assert_eq!(IDirect3DVolume8::LockBox(&mut ctx, vol, A, 0, 0), S_OK);
        assert_eq!(IDirect3DVolume8::UnlockBox(&mut ctx, vol), S_OK);
        IDirect3DVolume8::Release(&mut ctx, vol);
        assert_eq!(IDirect3DVolumeTexture8::Release(&mut ctx, v), 0);
    });
}

/// A second D3DLOCK_DISCARD of a buffer before it is drawn is turned into D3DLOCK_NOOVERWRITE,
/// so the first lock's writes stay; a draw makes the bound buffers discardable again. Wine:
/// dlls/d3d8/buffer.c d3d8_vertexbuffer_Lock ("Filtering out redundant discard"),
/// dlls/d3d8/device.c d3d8_device_DrawPrimitive (vb->discarded = false).
#[test]
fn second_discard_before_a_draw_is_nooverwrite() {
    in_own_process(
        concat!(
            module_path!(),
            "::second_discard_before_a_draw_is_nooverwrite"
        ),
        || {
            let mut ctx = setup();
            let (_, dev) = device(&mut ctx);
            assert_eq!(
                IDirect3DDevice8::CreateVertexBuffer(&mut ctx, dev, 64, 0, 0, 1, OUT),
                S_OK
            );
            let vb = out(&ctx);
            assert_eq!(
                IDirect3DDevice8::SetStreamSource(&mut ctx, dev, 0, vb, 16),
                S_OK
            );
            const DISCARD: u32 = 0x2000;
            const NOOVERWRITE: u32 = 0x1000;
            assert_eq!(super::filter_discard(vb, DISCARD), DISCARD);
            assert_eq!(super::filter_discard(vb, DISCARD), NOOVERWRITE);
            IDirect3DDevice8::DrawPrimitive(&mut ctx, dev, 4, 0, 1);
            assert_eq!(super::filter_discard(vb, DISCARD), DISCARD);
            // The buffer's last Release takes its mark with it (a new buffer at the same
            // address is a new object, as Wine's).
            IDirect3DDevice8::SetStreamSource(&mut ctx, dev, 0, 0, 0);
            assert_eq!(IDirect3DVertexBuffer8::Release(&mut ctx, vb), 0);
            assert_eq!(super::filter_discard(vb, DISCARD), DISCARD);
        },
    );
}

/// The device's handle table goes with the device: after its last Release a new device starts
/// with none of the old one's handles. Wine: dlls/d3d8/device.c d3d8_device_Release frees
/// device->handle_table.
#[test]
fn released_device_takes_its_handle_table() {
    in_own_process(
        concat!(module_path!(), "::released_device_takes_its_handle_table"),
        || {
            let mut ctx = setup();
            let (_, dev) = device(&mut ctx);
            assert_eq!(super::with_handles(|h| h.device), dev);
            assert_eq!(IDirect3DDevice8::Release(&mut ctx, dev), 0);
            assert_eq!(super::with_handles(|h| (h.device, h.entries.len())), (0, 0));
        },
    );
}

/// H139: releasing a d3d8 device while a vertex shader, pixel shader, and state block remain in
/// `d3d8::HANDLES` must defer `d3d8::on_device_freed` until `d3d9::STATE` (rank 33) is unlocked.
/// Calling `on_device_freed` while holding `d3d9::STATE` both violated the lock-rank DAG (rank 31
/// `d3d8::HANDLES` under rank 33 `d3d9::STATE`) and self-deadlocked when `drop_handles` re-entered
/// `d3d9::release`.
#[test]
fn nolock_h139_release_device_with_shaders_and_stateblock_avoids_deadlock() {
    crate::test_util::in_own_process_with_env(
        concat!(
            module_path!(),
            "::nolock_h139_release_device_with_shaders_and_stateblock_avoids_deadlock"
        ),
        &[
            ("THESEUS_THREADS", "parallel"),
            ("THESEUS_STRICT_LOCKS", "1"),
        ],
        || {
            let mut ctx = setup();
            let (_, dev) = device(&mut ctx);

            // Leave one vertex shader, one pixel shader, and one state block alive in HANDLES.
            let (decl, vs_code) = vs_decl_and_code();
            write_words(&mut ctx, A, &decl);
            write_words(&mut ctx, A + 0x100, &vs_code);
            assert_eq!(
                IDirect3DDevice8::CreateVertexShader(&mut ctx, dev, A, A + 0x100, OUT, 0),
                S_OK
            );
            let vs = out(&ctx);
            assert!(vs > translate::VS_HIGHESTFIXEDFXF);

            let ps_code = [
                asm::ps(1, 1),
                asm::ins(crate::d3d9::shader::op::MOV),
                asm::dst(reg::TEMP, 0, 0xf),
                asm::src(reg::INPUT, 0, "xyzw", 0),
                0x0000_ffff,
            ];
            write_words(&mut ctx, A + 0x200, &ps_code);
            assert_eq!(
                IDirect3DDevice8::CreatePixelShader(&mut ctx, dev, A + 0x200, OUT),
                S_OK
            );
            let ps = out(&ctx);
            assert!(ps > translate::VS_HIGHESTFIXEDFXF);

            assert_eq!(
                IDirect3DDevice8::CreateStateBlock(&mut ctx, dev, 1, OUT),
                S_OK
            );
            let sb = out(&ctx);
            assert_ne!(sb, 0);

            let d3d9_objs: Vec<u32> = super::with_handles(|h| {
                h.entries
                    .iter()
                    .flat_map(|e| match e {
                        super::Entry::Vs(v) => vec![v.shader, v.decl],
                        super::Entry::Ps(o, _) | super::Entry::Sb(o) => vec![*o],
                        super::Entry::Free => Vec::new(),
                    })
                    .filter(|&o| o != 0)
                    .collect()
            });
            assert_eq!(d3d9_objs.len(), 4);

            // Releasing the device must clear HANDLES and release every underlying d3d9 object
            // without tripping `lock_audit` or self-deadlocking on `d3d9::STATE`.
            assert_eq!(IDirect3DDevice8::Release(&mut ctx, dev), 0);
            assert_eq!(super::with_handles(|h| (h.device, h.entries.len())), (0, 0));
            let st = d3d9::lock();
            for obj in d3d9_objs {
                assert!(
                    !st.objects.contains_key(&obj),
                    "d3d8 handle d3d9 object {obj:#x} leaked after device release"
                );
            }
        },
    );
}

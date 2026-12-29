//! Unit tests for D3D9 device conformance fixes: SetCursorProperties, Draw*UP stream 0 stride,
//! DrawIndexedPrimitive with NULL IB, occlusion query viewport samples, UnlockRect on cube vs
//! non-lockable 2D surfaces, CreateOffscreenPlainSurface zero dims, GetAvailableTextureMem device
//! scoping, UpdateSurface locked source rejection, and CheckDeviceFormat on buffer rtypes.

use super::*;
use crate::test_util::in_own_process;

fn setup_device() -> (Context, u32) {
    let mut ctx = crate::test_util::context_of(1 << 20);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10000, 0x80000);
    let ret = crate::test_util::RET;
    unsafe {
        IDirect3D9::VTABLE = ret;
        IDirect3DDevice9::VTABLE = ret;
        IDirect3DSwapChain9::VTABLE = ret;
        IDirect3DSurface9::VTABLE = ret;
        IDirect3DVolume9::VTABLE = ret;
        IDirect3DVertexBuffer9::VTABLE = ret;
        IDirect3DIndexBuffer9::VTABLE = ret;
        IDirect3DTexture9::VTABLE = ret;
        IDirect3DCubeTexture9::VTABLE = ret;
        IDirect3DVolumeTexture9::VTABLE = ret;
        IDirect3DVertexDeclaration9::VTABLE = ret;
        IDirect3DVertexShader9::VTABLE = ret;
        IDirect3DPixelShader9::VTABLE = ret;
        IDirect3DStateBlock9::VTABLE = ret;
        IDirect3DQuery9::VTABLE = ret;
    }
    let d3d = Direct3DCreate9(&mut ctx, 32);
    let pp = 0x4000u32;
    let out = 0x4100u32;
    let params = [
        640u32,
        480,
        D3DFMT_X8R8G8B8,
        1,
        0,
        0,
        1,
        0,
        1,
        0,
        0,
        0,
        0,
        0,
    ];
    for (i, &w) in params.iter().enumerate() {
        ctx.memory.write::<u32>(pp + (i as u32) * 4, w);
    }
    assert_eq!(
        IDirect3D9::CreateDevice(&mut ctx, d3d, 0, 1, 0, 0x40, pp, out),
        S_OK
    );
    let dev = ctx.memory.read::<u32>(out);
    (ctx, dev)
}

#[test]
fn offscreen_plain_rejects_zero_dimensions() {
    in_own_process(
        concat!(module_path!(), "::offscreen_plain_rejects_zero_dimensions"),
        || {
            let (mut ctx, dev) = setup_device();
            let out = 0x4200u32;
            assert_eq!(
                IDirect3DDevice9::CreateOffscreenPlainSurface(
                    &mut ctx,
                    dev,
                    0,
                    1,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_SCRATCH,
                    out,
                    0,
                ),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::CreateOffscreenPlainSurface(
                    &mut ctx,
                    dev,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_SCRATCH,
                    out,
                    0,
                ),
                D3DERR_INVALIDCALL
            );
        },
    );
}

#[test]
fn update_surface_rejects_locked_source() {
    in_own_process(
        concat!(module_path!(), "::update_surface_rejects_locked_source"),
        || {
            let (mut ctx, dev) = setup_device();
            let (s_out, d_out, lr) = (0x4210u32, 0x4214u32, 0x4220u32);
            assert_eq!(
                IDirect3DDevice9::CreateOffscreenPlainSurface(
                    &mut ctx,
                    dev,
                    16,
                    16,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_SYSTEMMEM,
                    s_out,
                    0,
                ),
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::CreateOffscreenPlainSurface(
                    &mut ctx,
                    dev,
                    16,
                    16,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_DEFAULT,
                    d_out,
                    0,
                ),
                S_OK
            );
            let src = ctx.memory.read::<u32>(s_out);
            let dst = ctx.memory.read::<u32>(d_out);
            assert_eq!(IDirect3DSurface9::LockRect(&mut ctx, src, lr, 0, 0), S_OK);
            assert_eq!(
                IDirect3DDevice9::UpdateSurface(&mut ctx, dev, src, 0, dst, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(IDirect3DSurface9::UnlockRect(&mut ctx, src), S_OK);
            assert_eq!(
                IDirect3DDevice9::UpdateSurface(&mut ctx, dev, src, 0, dst, 0),
                S_OK
            );
        },
    );
}

#[test]
fn unlock_rect_cube_vs_non_lockable_2d() {
    in_own_process(
        concat!(module_path!(), "::unlock_rect_cube_vs_non_lockable_2d"),
        || {
            let (mut ctx, dev) = setup_device();
            let (tex_out, surf_out, cube_out) = (0x4230u32, 0x4234u32, 0x4238u32);
            // Default non-dynamic 2D texture is non-lockable: UnlockRect returns D3DERR_INVALIDCALL.
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    &mut ctx,
                    dev,
                    16,
                    16,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_DEFAULT,
                    tex_out,
                    0,
                ),
                S_OK
            );
            let tex = ctx.memory.read::<u32>(tex_out);
            assert_eq!(
                IDirect3DTexture9::GetSurfaceLevel(&mut ctx, tex, 0, surf_out),
                S_OK
            );
            let surf = ctx.memory.read::<u32>(surf_out);
            assert_eq!(
                IDirect3DSurface9::UnlockRect(&mut ctx, surf),
                D3DERR_INVALIDCALL
            );
            // Lockable managed cube texture: UnlockRect on already-unlocked face returns S_OK in D3D9.
            assert_eq!(
                IDirect3DDevice9::CreateCubeTexture(
                    &mut ctx,
                    dev,
                    16,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_MANAGED,
                    cube_out,
                    0,
                ),
                S_OK
            );
            let cube = ctx.memory.read::<u32>(cube_out);
            assert_eq!(
                IDirect3DCubeTexture9::UnlockRect(&mut ctx, cube, 1, 0),
                S_OK
            );
        },
    );
}

#[test]
fn cursor_properties_and_vidmem_accounting_per_device() {
    in_own_process(
        concat!(
            module_path!(),
            "::cursor_properties_and_vidmem_accounting_per_device"
        ),
        || {
            let (mut ctx, dev) = setup_device();
            // Cursor sized to largest power of two <= DESKTOP succeeds even in fullscreen 640x480
            // since GetAdapterDisplayMode reports DESKTOP.
            {
                let mut st = lock();
                st.present_params[8] = 0; // fullscreen
                st.present_params[0] = 640;
                st.present_params[1] = 480;
            }
            let cur_out = 0x4240u32;
            assert_eq!(
                IDirect3DDevice9::CreateOffscreenPlainSurface(
                    &mut ctx,
                    dev,
                    1024,
                    512,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_DEFAULT,
                    cur_out,
                    0,
                ),
                S_OK
            );
            let cur = ctx.memory.read::<u32>(cur_out);
            assert_eq!(
                IDirect3DDevice9::SetCursorProperties(&mut ctx, dev, 0, 0, cur),
                S_OK
            );

            // A stale default-pool surface owned by another device must not drain this device's vidmem.
            lock().objects.insert(
                0x7e_9999,
                Object {
                    kind: Some(Kind::Surface),
                    pool: D3DPOOL_DEFAULT,
                    size: crate::cpu_info::video_memory(),
                    owner: 0xdead_0001,
                    ..Default::default()
                },
            );
            // Also verify stale objects from an earlier generation whose owner pointer matches
            // `dev` (heap reuse) do not drain the current device's video memory.
            lock().objects.insert(
                0x7fff_0003,
                Object {
                    kind: Some(Kind::Surface),
                    pool: D3DPOOL_DEFAULT,
                    size: crate::cpu_info::video_memory(),
                    owner: dev,
                    owner_gen: 0,
                    ..Default::default()
                },
            );
            let before = IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, dev);
            assert!(before > 0, "stale-generation owner must not drain vidmem");
            let tex_out = 0x4244u32;
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    &mut ctx,
                    dev,
                    1024,
                    1024,
                    1,
                    D3DUSAGE_RENDERTARGET,
                    D3DFMT_X8R8G8B8,
                    D3DPOOL_DEFAULT,
                    tex_out,
                    0,
                ),
                S_OK
            );
            let after = IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, dev);
            assert!(before > after, "expected vidmem drop: {before} -> {after}");
        },
    );
}

#[test]
fn draw_indexed_null_ib_and_up_stream0_stride() {
    in_own_process(
        concat!(
            module_path!(),
            "::draw_indexed_null_ib_and_up_stream0_stride"
        ),
        || {
            let (mut ctx, dev) = setup_device();
            assert_eq!(IDirect3DDevice9::SetFVF(&mut ctx, dev, 0x002), S_OK);
            // Valid vertex decl + NULL index buffer succeeds as no-op.
            assert_eq!(
                IDirect3DDevice9::DrawIndexedPrimitive(&mut ctx, dev, 4, 0, 0, 4, 0, 2),
                S_OK
            );
            // Stream 0 stride is zeroed after a succeeded DrawPrimitiveUP.
            let vb_out = 0x4250u32;
            assert_eq!(
                IDirect3DDevice9::CreateVertexBuffer(
                    &mut ctx,
                    dev,
                    64,
                    0,
                    0,
                    D3DPOOL_DEFAULT,
                    vb_out,
                    0,
                ),
                S_OK
            );
            let vb = ctx.memory.read::<u32>(vb_out);
            assert_eq!(
                IDirect3DDevice9::SetStreamSource(&mut ctx, dev, 0, vb, 0, 16),
                S_OK
            );
            let quad = 0x4300u32;
            assert_eq!(
                IDirect3DDevice9::DrawPrimitiveUP(&mut ctx, dev, 4, 1, quad, 12),
                S_OK
            );
            let (out_vb, out_off, out_stride) = (0x4260u32, 0x4264u32, 0x4268u32);
            assert_eq!(
                IDirect3DDevice9::GetStreamSource(&mut ctx, dev, 0, out_vb, out_off, out_stride),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u32>(out_vb), 0);
            assert_eq!(ctx.memory.read::<u32>(out_off), 0);
            assert_eq!(ctx.memory.read::<u32>(out_stride), 0);
        },
    );
}

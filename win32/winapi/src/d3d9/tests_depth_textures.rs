//! C21: 2D depth-stencil textures (D24S8, D16, D24X8) with D3DUSAGE_DEPTHSTENCIL in
//! D3DPOOL_DEFAULT must be creatable (games use them for shadow maps), while cube/volume depth
//! textures and invalid pool/usage combinations are still refused.
// Wine: dlls/d3d9/tests/device.c test_resource_creation, dlls/wined3d/resource.c resource_init

use super::*;
use crate::test_util::{context_with, in_own_process};

const A: u32 = 0x2000;
const OUT: u32 = 0x3000;

fn setup() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::Heap::new(0x2_0000, 0xc_0000);
    let ret = crate::test_util::RET;
    unsafe {
        IDirect3D9::VTABLE = ret;
        IDirect3DDevice9::VTABLE = ret;
        IDirect3DSurface9::VTABLE = ret;
        IDirect3DSwapChain9::VTABLE = ret;
        IDirect3DTexture9::VTABLE = ret;
        IDirect3DCubeTexture9::VTABLE = ret;
        IDirect3DVolumeTexture9::VTABLE = ret;
    }
    ctx
}

fn make_device(ctx: &mut Context, d3d: u32, hwnd: u32) -> u32 {
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8], pp[9], pp[10]) =
        (64, 64, D3DFMT_X8R8G8B8, 1, 1, 1, 1, D3DFMT_D24S8);
    ctx.memory.write(A, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, hwnd, 0x40, A, OUT),
        S_OK
    );
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn depth_stencil_2d_textures_allowed_and_invalid_combos_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::depth_stencil_2d_textures_allowed_and_invalid_combos_refused"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let host = crate::user32::create_host_window("t", 64, 64).to_raw();
            let d3d = Direct3DCreate9(ctx, 32);
            let dev = make_device(ctx, d3d, host);

            // Shadow-map depth textures: D24S8, D16, D24X8 in D3DPOOL_DEFAULT with
            // D3DUSAGE_DEPTHSTENCIL must succeed and bind as a depth-stencil surface.
            for fmt in [format::fmt::D24S8, format::fmt::D16, format::fmt::D24X8] {
                ctx.memory.write::<u32>(OUT, 0);
                assert_eq!(
                    IDirect3DDevice9::CreateTexture(
                        ctx,
                        dev,
                        256,
                        256,
                        1,
                        D3DUSAGE_DEPTHSTENCIL,
                        fmt,
                        D3DPOOL_DEFAULT,
                        OUT,
                        0,
                    ),
                    S_OK,
                    "CreateTexture depth format {fmt:#x}"
                );
                let tex = ctx.memory.read::<u32>(OUT);
                assert_ne!(tex, 0);
                assert_eq!(IDirect3DTexture9::GetSurfaceLevel(ctx, tex, 0, OUT), S_OK);
                let surf = ctx.memory.read::<u32>(OUT);
                assert_eq!(
                    IDirect3DDevice9::SetDepthStencilSurface(ctx, dev, surf),
                    S_OK
                );
                assert_eq!(IDirect3DDevice9::SetDepthStencilSurface(ctx, dev, 0), S_OK);
                IDirect3DSurface9::Release(ctx, surf);
                IDirect3DTexture9::Release(ctx, tex);
            }

            // R16: D3DPOOL_DEFAULT depth textures with usage 0 or D3DUSAGE_DYNAMIC, and cube
            // depth textures, must succeed as on main (Wine: d3d9/tests/device.c
            // test_resource_access).
            for usage in [0u32, D3DUSAGE_DYNAMIC] {
                ctx.memory.write::<u32>(OUT, 0);
                assert_eq!(
                    IDirect3DDevice9::CreateTexture(
                        ctx,
                        dev,
                        16,
                        16,
                        1,
                        usage,
                        format::fmt::D24S8,
                        D3DPOOL_DEFAULT,
                        OUT,
                        0,
                    ),
                    S_OK,
                    "2D depth texture with usage {usage:#x}"
                );
                let tex = ctx.memory.read::<u32>(OUT);
                assert_ne!(tex, 0);
                IDirect3DTexture9::Release(ctx, tex);
            }
            for usage in [D3DUSAGE_DEPTHSTENCIL, 0u32, D3DUSAGE_DYNAMIC] {
                ctx.memory.write::<u32>(OUT, 0);
                assert_eq!(
                    IDirect3DDevice9::CreateCubeTexture(
                        ctx,
                        dev,
                        16,
                        1,
                        usage,
                        format::fmt::D24S8,
                        D3DPOOL_DEFAULT,
                        OUT,
                        0,
                    ),
                    S_OK,
                    "cube depth texture with usage {usage:#x}"
                );
                let ctex = ctx.memory.read::<u32>(OUT);
                assert_ne!(ctex, 0);
                IDirect3DCubeTexture9::Release(ctx, ctex);
            }

            // Near misses that must still be refused:
            // - non-DEFAULT pools (MANAGED, SYSTEMMEM, SCRATCH)
            for pool in [D3DPOOL_MANAGED, D3DPOOL_SYSTEMMEM, D3DPOOL_SCRATCH] {
                assert_eq!(
                    IDirect3DDevice9::CreateTexture(
                        ctx,
                        dev,
                        16,
                        16,
                        1,
                        D3DUSAGE_DEPTHSTENCIL,
                        format::fmt::D24S8,
                        pool,
                        OUT,
                        0,
                    ),
                    D3DERR_INVALIDCALL,
                    "depth texture in pool {pool}"
                );
            }
            // - invalid usages (RENDERTARGET, DYNAMIC | DEPTHSTENCIL)
            for usage in [
                D3DUSAGE_RENDERTARGET,
                D3DUSAGE_DYNAMIC | D3DUSAGE_DEPTHSTENCIL,
            ] {
                assert_eq!(
                    IDirect3DDevice9::CreateTexture(
                        ctx,
                        dev,
                        16,
                        16,
                        1,
                        usage,
                        format::fmt::D24S8,
                        D3DPOOL_DEFAULT,
                        OUT,
                        0,
                    ),
                    D3DERR_INVALIDCALL,
                    "depth texture with usage {usage:#x}"
                );
            }
            // - volume textures with depth formats
            assert_eq!(
                IDirect3DDevice9::CreateVolumeTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    4,
                    1,
                    D3DUSAGE_DEPTHSTENCIL,
                    format::fmt::D24S8,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0,
                ),
                D3DERR_INVALIDCALL
            );

            assert_eq!(IDirect3DDevice9::Release(ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(ctx, d3d), 0);
        },
    );
}

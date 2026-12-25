//! Resource creation, lockability, StretchRect, SetRenderTarget/SetDepthStencilSurface,
//! GetRenderTargetData, and CreateQuery validation (Wine: d3d9/tests/device.c).

use super::*;
use crate::test_util::{context_with, in_own_process};

const A: u32 = 0x2000;
const OUT: u32 = 0x3000;
const OUT2: u32 = 0x3004;
const LR: u32 = 0x3020;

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
        IDirect3DVolume9::VTABLE = ret;
        IDirect3DVertexBuffer9::VTABLE = ret;
        IDirect3DIndexBuffer9::VTABLE = ret;
        IDirect3DQuery9::VTABLE = ret;
    }
    ctx
}

fn make_device(ctx: &mut Context, d3d: u32, hwnd: u32, flags: u32) -> u32 {
    let mut pp = [0u32; 14];
    (
        pp[0], pp[1], pp[2], pp[3], pp[6], pp[8], pp[9], pp[10], pp[11],
    ) = (64, 64, D3DFMT_X8R8G8B8, 1, 1, 1, 1, D3DFMT_D24S8, flags);
    ctx.memory.write(A, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, hwnd, 0x40, A, OUT),
        S_OK
    );
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn resource_creation_locking_and_rt_validation() {
    in_own_process(
        concat!(
            module_path!(),
            "::resource_creation_locking_and_rt_validation"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let host = crate::user32::create_host_window("t", 64, 64).to_raw();
            let d3d = Direct3DCreate9(ctx, 32);
            let dev = make_device(ctx, d3d, host, 0);

            // pSharedHandle != NULL returns E_NOTIMPL and clears *out.
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_DEFAULT,
                    OUT,
                    A
                ),
                E_NOTIMPL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);

            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirect3DDevice9::CreateVertexBuffer(ctx, dev, 64, 0, 0, D3DPOOL_DEFAULT, OUT, A),
                E_NOTIMPL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0xdead_beef);

            // D3DFMT_UNKNOWN returns D3DERR_INVALIDCALL and clears *out.
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    1,
                    0,
                    D3DFMT_UNKNOWN,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);

            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirect3DDevice9::CreateOffscreenPlainSurface(
                    ctx,
                    dev,
                    16,
                    16,
                    D3DFMT_UNKNOWN,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);

            // DXT1 non-4x4 dimensions are rejected in 2D, Cube, Volume, and Surface.
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    1,
                    1,
                    1,
                    0,
                    D3DFMT_DXT1,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(
                IDirect3DDevice9::CreateVolumeTexture(
                    ctx,
                    dev,
                    2,
                    4,
                    2,
                    1,
                    0,
                    D3DFMT_DXT1,
                    D3DPOOL_SCRATCH,
                    OUT,
                    0
                ),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    4,
                    4,
                    1,
                    0,
                    D3DFMT_DXT1,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let dxt = ctx.memory.read::<u32>(OUT);
            IDirect3DTexture9::Release(ctx, dxt);

            // Volume texture D3DUSAGE_DYNAMIC + MANAGED/SCRATCH rejected; DEFAULT non-dynamic
            // volume LockBox rejected with pBits = NULL.
            assert_eq!(
                IDirect3DDevice9::CreateVolumeTexture(
                    ctx,
                    dev,
                    4,
                    4,
                    4,
                    1,
                    D3DUSAGE_DYNAMIC,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_MANAGED,
                    OUT,
                    0
                ),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::CreateVolumeTexture(
                    ctx,
                    dev,
                    4,
                    4,
                    4,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let vol_def = ctx.memory.read::<u32>(OUT);
            ctx.memory.write::<[u32; 3]>(LR, [1, 1, 0xdead_beef]);
            assert_eq!(
                IDirect3DVolumeTexture9::LockBox(ctx, vol_def, 0, LR, 0, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(LR + 8), 0);
            IDirect3DVolumeTexture9::Release(ctx, vol_def);

            // Non-depth format rejected by CreateDepthStencilSurface; depth format allowed in
            // D3DPOOL_DEFAULT CreateTexture (R16, Wine tests/device.c test_resource_access) and
            // rejected in D3DPOOL_MANAGED.
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirect3DDevice9::CreateDepthStencilSurface(
                    ctx,
                    dev,
                    16,
                    16,
                    D3DFMT_A8R8G8B8,
                    0,
                    0,
                    1,
                    OUT,
                    0
                ),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    1,
                    0,
                    D3DFMT_D24S8,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let dtex = ctx.memory.read::<u32>(OUT);
            IDirect3DTexture9::Release(ctx, dtex);
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    1,
                    0,
                    D3DFMT_D24S8,
                    D3DPOOL_MANAGED,
                    OUT,
                    0
                ),
                D3DERR_INVALIDCALL
            );
            // Managed offscreen plain surface rejected.
            assert_eq!(
                IDirect3DDevice9::CreateOffscreenPlainSurface(
                    ctx,
                    dev,
                    16,
                    16,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_MANAGED,
                    OUT,
                    0
                ),
                D3DERR_INVALIDCALL
            );

            // LockRect refused on non-dynamic DEFAULT texture, non-lockable RT, and non-lockable
            // backbuffer.
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    ctx,
                    dev,
                    16,
                    16,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let tex_def = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DTexture9::GetSurfaceLevel(ctx, tex_def, 0, OUT),
                S_OK
            );
            let tex_surf = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DSurface9::LockRect(ctx, tex_surf, LR, 0, 0),
                D3DERR_INVALIDCALL
            );
            // Non-RT surface rejected by SetRenderTarget; non-DS rejected by SetDepthStencilSurface.
            assert_eq!(
                IDirect3DDevice9::SetRenderTarget(ctx, dev, 0, tex_surf),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::SetDepthStencilSurface(ctx, dev, tex_surf),
                D3DERR_INVALIDCALL
            );
            // StretchRect: Texture -> Texture rejected, Texture -> RT accepted.
            assert_eq!(
                IDirect3DDevice9::StretchRect(ctx, dev, tex_surf, 0, tex_surf, 0, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::CreateRenderTarget(
                    ctx,
                    dev,
                    16,
                    16,
                    D3DFMT_A8R8G8B8,
                    0,
                    0,
                    0,
                    OUT,
                    0
                ),
                S_OK
            );
            let rt_nolock = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DSurface9::LockRect(ctx, rt_nolock, LR, 0, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::StretchRect(ctx, dev, tex_surf, 0, rt_nolock, 0, 0),
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::StretchRect(ctx, dev, rt_nolock, 0, tex_surf, 0, 0),
                D3DERR_INVALIDCALL
            );
            // GetRenderTargetData rejects NULL source or destination.
            assert_eq!(
                IDirect3DDevice9::GetRenderTargetData(ctx, dev, 0, tex_surf),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::GetRenderTargetData(ctx, dev, rt_nolock, 0),
                D3DERR_INVALIDCALL
            );

            // Non-lockable backbuffer rejects LockRect.
            assert_eq!(
                IDirect3DDevice9::GetBackBuffer(ctx, dev, 0, 0, 0, OUT),
                S_OK
            );
            let bb = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DSurface9::LockRect(ctx, bb, LR, 0, 0),
                D3DERR_INVALIDCALL
            );
            IDirect3DSurface9::Release(ctx, bb);

            // CreateQuery rejects invalid types without touching *ppQuery.
            ctx.memory.write::<u32>(OUT, 0xdead_beef);
            assert_eq!(
                IDirect3DDevice9::CreateQuery(ctx, dev, 0, OUT),
                D3DERR_NOTAVAILABLE
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), 0xdead_beef);
            assert_eq!(
                IDirect3DDevice9::CreateQuery(ctx, dev, 8, 0), // D3DQUERYTYPE_EVENT
                S_OK
            );

            // Device mismatch in SetRenderTarget preserves original device's RT0.
            assert_eq!(IDirect3DDevice9::GetRenderTarget(ctx, dev, 0, OUT), S_OK);
            let dev1_rt = ctx.memory.read::<u32>(OUT);
            let dev2 = make_device(ctx, d3d, host, 0);
            assert_eq!(
                IDirect3DDevice9::CreateRenderTarget(
                    ctx,
                    dev2,
                    16,
                    16,
                    D3DFMT_A8R8G8B8,
                    0,
                    0,
                    0,
                    OUT,
                    0
                ),
                S_OK
            );
            let dev2_rt = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::SetRenderTarget(ctx, dev, 0, dev2_rt),
                D3DERR_INVALIDCALL
            );
            assert_eq!(IDirect3DDevice9::GetRenderTarget(ctx, dev, 0, OUT2), S_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT2), dev1_rt);

            IDirect3DSurface9::Release(ctx, dev1_rt);
            IDirect3DSurface9::Release(ctx, dev1_rt);
            IDirect3DSurface9::Release(ctx, dev2_rt);
            IDirect3DSurface9::Release(ctx, rt_nolock);
            IDirect3DSurface9::Release(ctx, tex_surf);
            IDirect3DTexture9::Release(ctx, tex_def);
            assert_eq!(IDirect3DDevice9::Release(ctx, dev2), 0);
            assert_eq!(IDirect3DDevice9::Release(ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(ctx, d3d), 0);
        },
    );
}

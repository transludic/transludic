//! A d3d9 device's reference count: the device holds its IDirect3D9, and what it makes holds
//! the device while the program holds it. Expected values ported from Wine's
//! dlls/d3d9/tests/device.c test_refcount (the CHECK_CALL/CHECK_REFCOUNT device counts).

use super::*;
use crate::test_util::{context_with, in_own_process};

const A: u32 = 0x2000;
const OUT: u32 = 0x3000;
const OUT2: u32 = 0x3010;
const IID: u32 = 0x3100;
/// IID_IDirect3DSwapChain9 {794950f2-adfc-458a-905e-10a10b0b503b}.
const IID_SWAPCHAIN9: [u8; 16] = [
    0xf2, 0x50, 0x49, 0x79, 0xfc, 0xad, 0x8a, 0x45, 0x90, 0x5e, 0x10, 0xa1, 0x0b, 0x0b, 0x50, 0x3b,
];

fn setup() -> Context {
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::Heap::new(0x2_0000, 0xc_0000);
    unsafe {
        IDirect3D9::VTABLE = 0x7200;
        IDirect3DDevice9::VTABLE = 0x7204;
        IDirect3DSurface9::VTABLE = 0x7208;
        IDirect3DSwapChain9::VTABLE = 0x720c;
        let ret = crate::test_util::RET;
        IDirect3DTexture9::VTABLE = ret;
        IDirect3DVolumeTexture9::VTABLE = ret;
        IDirect3DVolume9::VTABLE = ret;
        IDirect3DVertexBuffer9::VTABLE = ret;
        IDirect3DVertexDeclaration9::VTABLE = ret;
        IDirect3DStateBlock9::VTABLE = ret;
    }
    ctx
}

/// A 64x64 windowed device with an automatic D24S8 depth buffer.
fn device(ctx: &mut Context, d3d: u32) -> u32 {
    let host = crate::user32::create_host_window("t", 64, 64).to_raw();
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8], pp[9], pp[10]) =
        (64, 64, D3DFMT_X8R8G8B8, 1, 1, 1, 1, D3DFMT_D24S8);
    ctx.memory.write(A, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, host, 0x40, A, OUT),
        S_OK
    );
    ctx.memory.read::<u32>(OUT)
}

/// The device's count, read as Wine's get_refcount does (AddRef, then Release's result).
fn refs(ctx: &mut Context, device: u32) -> u32 {
    IDirect3DDevice9::AddRef(ctx, device);
    IDirect3DDevice9::Release(ctx, device)
}

/// The device holds its IDirect3D9 (test_refcount: CHECK_REFCOUNT(d3d, 2) after CreateDevice,
/// 3 after GetDirect3D), and lets go of it when it goes (CHECK_RELEASE_REFCOUNT(d3d, 0)).
#[test]
fn device_holds_its_d3d() {
    in_own_process(concat!(module_path!(), "::device_holds_its_d3d"), || {
        let mut ctx = setup();
        let d3d = Direct3DCreate9(&mut ctx, 32);
        let dev = device(&mut ctx, d3d);
        assert_eq!(IDirect3D9::AddRef(&mut ctx, d3d), 3);
        assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 2);
        assert_eq!(IDirect3DDevice9::GetDirect3D(&mut ctx, dev, OUT2), S_OK);
        assert_eq!(ctx.memory.read::<u32>(OUT2), d3d);
        assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 2);
        assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
        assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 0);
    });
}

/// The device's own swap chain, back buffer and depth stencil start with no references: the
/// first one the program takes counts on the device, the last given back uncounts it, and a
/// Release at 0 stays 0 (test_refcount's implicit-surface block).
#[test]
fn own_objects_count_on_the_device_while_held() {
    in_own_process(
        concat!(
            module_path!(),
            "::own_objects_count_on_the_device_while_held"
        ),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d);
            assert_eq!(refs(&mut ctx, dev), 1);
            assert_eq!(IDirect3DDevice9::GetSwapChain(&mut ctx, dev, 0, OUT), S_OK);
            let sc = ctx.memory.read::<u32>(OUT);
            assert_eq!(refs(&mut ctx, dev), 2);
            assert_eq!(
                IDirect3DDevice9::GetRenderTarget(&mut ctx, dev, 0, OUT),
                S_OK
            );
            let rt = ctx.memory.read::<u32>(OUT);
            assert_eq!(refs(&mut ctx, dev), 3);
            assert_eq!(IDirect3DSurface9::AddRef(&mut ctx, rt), 2);
            assert_eq!(refs(&mut ctx, dev), 3);
            assert_eq!(IDirect3DSurface9::Release(&mut ctx, rt), 1);
            assert_eq!(IDirect3DSurface9::Release(&mut ctx, rt), 0);
            assert_eq!(refs(&mut ctx, dev), 2);
            assert_eq!(IDirect3DSurface9::Release(&mut ctx, rt), 0);
            assert_eq!(refs(&mut ctx, dev), 2);
            assert_eq!(
                IDirect3DDevice9::GetDepthStencilSurface(&mut ctx, dev, OUT),
                S_OK
            );
            let ds = ctx.memory.read::<u32>(OUT);
            assert_eq!(refs(&mut ctx, dev), 3);
            assert_eq!(IDirect3DSurface9::Release(&mut ctx, ds), 0);
            assert_eq!(refs(&mut ctx, dev), 2);
            assert_eq!(IDirect3DSwapChain9::Release(&mut ctx, sc), 0);
            assert_eq!(refs(&mut ctx, dev), 1);
            assert_eq!(IDirect3DSwapChain9::Release(&mut ctx, sc), 0);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
        },
    );
}

/// A resource holds the device: the program's Release of the device returns what's left, and
/// the device goes with the last resource (test_refcount's CHECK_CALL(..., device, ++refcount)
/// after each Create*, and the cleanup's CHECK_RELEASE(..., device, --refcount)).
#[test]
fn resources_hold_the_device() {
    in_own_process(
        concat!(module_path!(), "::resources_hold_the_device"),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d);
            assert_eq!(
                IDirect3DDevice9::CreateVertexBuffer(
                    &mut ctx,
                    dev,
                    16,
                    0,
                    2,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let vb = ctx.memory.read::<u32>(OUT);
            assert_eq!(refs(&mut ctx, dev), 2);
            assert_eq!(
                IDirect3DDevice9::CreateStateBlock(&mut ctx, dev, 1, OUT),
                S_OK
            );
            let sb = ctx.memory.read::<u32>(OUT);
            assert_eq!(refs(&mut ctx, dev), 3);
            // SetStreamSource doesn't count on the buffer (test_refcount: CHECK_CALL(...,
            // "SetStreamSource", pVertexBuffer, tmp)), nor on the device.
            assert_eq!(
                IDirect3DDevice9::SetStreamSource(&mut ctx, dev, 0, vb, 0, 12),
                S_OK
            );
            assert_eq!(refs(&mut ctx, dev), 3);
            assert_eq!(
                IDirect3DDevice9::SetStreamSource(&mut ctx, dev, 0, 0, 0, 0),
                S_OK
            );
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 2);
            assert_eq!(IDirect3DVertexBuffer9::Release(&mut ctx, vb), 0);
            assert!(lock().objects.contains_key(&dev));
            assert_eq!(IDirect3D9::AddRef(&mut ctx, d3d), 3);
            assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 2);
            // The last one takes the device, and the device its IDirect3D9 reference.
            assert_eq!(IDirect3DStateBlock9::Release(&mut ctx, sb), 0);
            assert!(!lock().objects.contains_key(&dev));
            assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 0);
        },
    );
}

/// An additional swap chain holds the device; its back buffer counts on the device while held,
/// not on the chain, and its container is the chain (test_refcount: GetBackBuffer
/// ++refcount, CHECK_REFCOUNT(pSwapChain, 1), CHECK_SURFACE_CONTAINER(pBackBuffer,
/// IID_IDirect3DSwapChain9, pSwapChain)).
#[test]
fn additional_swap_chain_back_buffer() {
    in_own_process(
        concat!(module_path!(), "::additional_swap_chain_back_buffer"),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d);
            let mut pp = [0u32; 14];
            (pp[2], pp[6], pp[8], pp[9], pp[10]) = (D3DFMT_A8R8G8B8, 1, 1, 1, D3DFMT_D24S8);
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3DDevice9::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT),
                S_OK
            );
            let sc = ctx.memory.read::<u32>(OUT);
            assert_eq!(refs(&mut ctx, dev), 2);
            assert_eq!(
                IDirect3DSwapChain9::GetBackBuffer(&mut ctx, sc, 0, 0, OUT),
                S_OK
            );
            let bb = ctx.memory.read::<u32>(OUT);
            assert_eq!(refs(&mut ctx, dev), 3);
            assert_eq!(IDirect3DSwapChain9::AddRef(&mut ctx, sc), 2);
            assert_eq!(IDirect3DSwapChain9::Release(&mut ctx, sc), 1);
            ctx.memory.write(IID, IID_SWAPCHAIN9);
            assert_eq!(
                IDirect3DSurface9::GetContainer(&mut ctx, bb, IID, OUT2),
                S_OK
            );
            assert_eq!(ctx.memory.read::<u32>(OUT2), sc);
            assert_eq!(IDirect3DSwapChain9::Release(&mut ctx, sc), 1);
            assert_eq!(IDirect3DSurface9::Release(&mut ctx, bb), 0);
            assert_eq!(refs(&mut ctx, dev), 2);
            assert_eq!(IDirect3DSwapChain9::Release(&mut ctx, sc), 0);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
        },
    );
}

/// A mipmapped texture holds the device once, not once per level, and its levels count on the
/// texture (test_refcount: CreateTexture(32, 32, 3 levels) and CreateVolumeTexture(32, 32, 2,
/// 0 levels) are each CHECK_CALL(..., device, ++refcount); GetSurfaceLevel
/// CHECK_REFCOUNT(device, refcount) and CHECK_ADDREF_REFCOUNT on the texture; Wine
/// d3d9/surface.c d3d9_surface_AddRef forwards to the container). test_mipmap_levels ends
/// with Release(device) == 0 after releasing its textures.
#[test]
fn mipmapped_textures_hold_the_device_once() {
    in_own_process(
        concat!(module_path!(), "::mipmapped_textures_hold_the_device_once"),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d);
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    &mut ctx,
                    dev,
                    32,
                    32,
                    3,
                    0,
                    D3DFMT_X8R8G8B8,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let tex = ctx.memory.read::<u32>(OUT);
            assert_eq!(refs(&mut ctx, dev), 2);
            assert_eq!(
                IDirect3DTexture9::GetSurfaceLevel(&mut ctx, tex, 1, OUT2),
                S_OK
            );
            let level = ctx.memory.read::<u32>(OUT2);
            assert_eq!(refs(&mut ctx, dev), 2);
            assert_eq!(IDirect3DTexture9::AddRef(&mut ctx, tex), 3);
            assert_eq!(IDirect3DTexture9::Release(&mut ctx, tex), 2);
            assert_eq!(IDirect3DSurface9::Release(&mut ctx, level), 1);
            assert_eq!(
                IDirect3DDevice9::CreateVolumeTexture(
                    &mut ctx,
                    dev,
                    32,
                    32,
                    2,
                    0,
                    0,
                    D3DFMT_X8R8G8B8,
                    D3DPOOL_DEFAULT,
                    OUT,
                    0
                ),
                S_OK
            );
            let vol = ctx.memory.read::<u32>(OUT);
            assert_eq!(refs(&mut ctx, dev), 3);
            assert_eq!(IDirect3DVolumeTexture9::Release(&mut ctx, vol), 0);
            assert_eq!(IDirect3DTexture9::Release(&mut ctx, tex), 0);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 0);
        },
    );
}

/// A declaration with D3DDECLTYPE_UNUSED on a real stream is E_FAIL with nothing made, so
/// nothing holds the device (tests/device.c test_unused_declaration_type: four rows, each
/// E_FAIL, then Release(device) == 0; Wine d3d9/vertexdeclaration.c,
/// wined3d/vertexdeclaration.c's unsupported-format E_INVALIDARG).
#[test]
fn unused_declaration_type_is_refused() {
    in_own_process(
        concat!(module_path!(), "::unused_declaration_type_is_refused"),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d);
            // {stream, offset, type, method, usage, usage index}, then D3DDECL_END.
            let row = |stream: u16, usage: u8, index: u8| -> [u8; 24] {
                let mut e = [0u8; 24];
                e[4] = 2; // POSITION FLOAT3 at stream 0, offset 0
                e[8..10].copy_from_slice(&stream.to_le_bytes());
                e[10] = 16;
                e[12] = 17; // D3DDECLTYPE_UNUSED
                e[14] = usage;
                e[15] = index;
                e[16] = 0xff;
                e[20] = 17;
                e
            };
            const E_FAIL: u32 = 0x8000_4005;
            for (stream, usage, index) in [(0, 5, 12), (1, 5, 12), (0, 3, 0), (1, 3, 0)] {
                ctx.memory.write(A, row(stream, usage, index));
                ctx.memory.write::<u32>(OUT, 0);
                assert_eq!(
                    IDirect3DDevice9::CreateVertexDeclaration(&mut ctx, dev, A, OUT),
                    E_FAIL
                );
            }
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 0);
        },
    );
}

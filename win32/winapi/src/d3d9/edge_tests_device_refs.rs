//! A d3d9 device's reference count: the device holds its IDirect3D9, and what it makes holds
//! the device while the program holds it. Expected values from Wine's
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

/// An additional swap chain released before the back buffer the program holds: the back buffer
/// stays alive, and its own last Release gives back its device reference, so the device goes
/// on its last Release. Wine 12.0-rc1: d3d9/swapchain.c d3d9_swapchain_Release returns 0 and
/// releases the device; d3d9/surface.c d3d9_surface_AddRef/Release incref/decref
/// surface->swapchain (the wined3d chain outlives the d3d9 one while its back buffer is held),
/// and the surface's last Release releases its parent device.
#[test]
fn chain_released_before_its_back_buffer() {
    in_own_process(
        concat!(module_path!(), "::chain_released_before_its_back_buffer"),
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
            assert_eq!(
                IDirect3DSwapChain9::GetBackBuffer(&mut ctx, sc, 0, 0, OUT),
                S_OK
            );
            let bb = ctx.memory.read::<u32>(OUT);
            assert_eq!(refs(&mut ctx, dev), 3);
            assert_eq!(IDirect3DSwapChain9::Release(&mut ctx, sc), 0);
            assert_eq!(refs(&mut ctx, dev), 2);
            assert!(lock().objects.contains_key(&bb));
            assert_eq!(IDirect3DSurface9::AddRef(&mut ctx, bb), 2);
            assert_eq!(IDirect3DSurface9::Release(&mut ctx, bb), 1);
            assert_eq!(IDirect3DSurface9::Release(&mut ctx, bb), 0);
            assert!(!lock().objects.contains_key(&bb));
            assert_eq!(refs(&mut ctx, dev), 1);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert!(!lock().objects.contains_key(&dev));
            assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 0);
        },
    );
}

/// A back buffer held past its swap chain's Release isn't counted by GetAvailableTextureMem,
/// before or after the chain goes, nor when it goes itself. Wine 12.0-rc1: wined3d/swapchain.c
/// swapchain_create_texture makes a chain's back buffers with usage 0, no
/// WINED3DUSAGE_VIDMEM_ACCOUNTING, so wined3d/resource.c resource_init/resource_cleanup never add
/// them to the device's adapter vidmem (d3d9/device.c d3d9_device_GetAvailableTextureMem); the
/// chain's Release doesn't change the back buffer's wined3d resource, which is kept by its
/// surface's reference (d3d9/surface.c d3d9_surface_AddRef/Release incref/decref
/// surface->swapchain). So the reading stays what it was before the chain was made.
#[test]
fn detached_back_buffer_not_counted() {
    in_own_process(
        concat!(module_path!(), "::detached_back_buffer_not_counted"),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d);
            let mem = |ctx: &mut Context| IDirect3DDevice9::GetAvailableTextureMem(ctx, dev);
            let start = mem(&mut ctx);
            let mut pp = [0u32; 14];
            (pp[0], pp[1], pp[2], pp[6], pp[8], pp[9], pp[10]) =
                (32, 32, D3DFMT_A8R8G8B8, 1, 1, 1, D3DFMT_D24S8);
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3DDevice9::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT),
                S_OK
            );
            let sc = ctx.memory.read::<u32>(OUT);
            assert_eq!(mem(&mut ctx), start);
            assert_eq!(
                IDirect3DSwapChain9::GetBackBuffer(&mut ctx, sc, 0, 0, OUT),
                S_OK
            );
            let bb = ctx.memory.read::<u32>(OUT);
            assert_eq!(mem(&mut ctx), start);
            assert_eq!(IDirect3DSwapChain9::Release(&mut ctx, sc), 0);
            {
                let st = lock();
                let o = &st.objects[&bb];
                assert!(o.detached && !o.implicit && o.size > 0);
                assert_eq!(o.pool, D3DPOOL_DEFAULT);
            }
            assert_eq!(mem(&mut ctx), start);
            assert!(!crate::faked::snapshot().iter().any(|f| {
                f.1 == "d3d9"
                    && f.2
                        .starts_with("GetAvailableTextureMem: CreateRenderTarget")
                    && f.3 > 0
            }));
            assert_eq!(IDirect3DSurface9::Release(&mut ctx, bb), 0);
            assert!(!lock().objects.contains_key(&bb));
            assert_eq!(mem(&mut ctx), start);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 0);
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
                let [s0, s1] = stream.to_le_bytes();
                [
                    0, 0, 0, 0, 2, 0, 0, 0, // POSITION FLOAT3 at stream 0, offset 0
                    s0, s1, 16, 0, 17, 0, usage, index, // D3DDECLTYPE_UNUSED
                    0xff, 0, 0, 0, 17, 0, 0, 0, // D3DDECL_END
                ]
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

/// CreateRenderTarget and CreateDepthStencilSurface refuse a multisample type the adapter
/// doesn't offer (Wine tests/device.c test_invalid_multisample, its "not available" branches;
/// wined3d/texture.c wined3d_texture_init's multisample check, NOTAVAILABLE made INVALIDCALL by
/// d3d9_device_create_surface). This adapter offers none (CheckDeviceMultiSampleType), so
/// nothing is created and the device ends with no references left.
#[test]
fn unavailable_multisample_surfaces_are_refused() {
    in_own_process(
        concat!(
            module_path!(),
            "::unavailable_multisample_surfaces_are_refused"
        ),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d);
            // D3DMULTISAMPLE_NONMASKABLE (1), 2_SAMPLES, 15_SAMPLES.
            for ms in [1, 2, 15] {
                assert_eq!(
                    IDirect3D9::CheckDeviceMultiSampleType(
                        &mut ctx,
                        d3d,
                        0,
                        1,
                        D3DFMT_X8R8G8B8,
                        1,
                        ms,
                        0
                    ),
                    D3DERR_NOTAVAILABLE
                );
                assert_eq!(
                    IDirect3DDevice9::CreateRenderTarget(
                        &mut ctx,
                        dev,
                        128,
                        128,
                        D3DFMT_X8R8G8B8,
                        ms,
                        0,
                        0,
                        OUT2,
                        0
                    ),
                    D3DERR_INVALIDCALL
                );
                assert_eq!(
                    IDirect3DDevice9::CreateDepthStencilSurface(
                        &mut ctx,
                        dev,
                        128,
                        128,
                        D3DFMT_D24S8,
                        ms,
                        0,
                        0,
                        OUT2,
                        0
                    ),
                    D3DERR_INVALIDCALL
                );
            }
            // D3DMULTISAMPLE_NONE still makes one.
            assert_eq!(
                IDirect3DDevice9::CreateRenderTarget(
                    &mut ctx,
                    dev,
                    128,
                    128,
                    D3DFMT_X8R8G8B8,
                    0,
                    0,
                    0,
                    OUT2,
                    0
                ),
                S_OK
            );
            let rt = ctx.memory.read::<u32>(OUT2);
            assert_eq!(IDirect3DSurface9::Release(&mut ctx, rt), 0);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 0);
        },
    );
}

/// CreateAdditionalSwapChain makes windowed chains only, and none while the device is
/// fullscreen (Wine d3d9/device.c d3d9_device_CreateAdditionalSwapChain; tests/device.c
/// test_swapchain's D3DERR_INVALIDCALL checks after the chains are released).
#[test]
fn additional_swap_chains_are_windowed_only() {
    in_own_process(
        concat!(module_path!(), "::additional_swap_chains_are_windowed_only"),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d);
            let mut pp = [0u32; 14];
            (pp[3], pp[6]) = (1, 1); // one back buffer, D3DSWAPEFFECT_DISCARD
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3DDevice9::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT2),
                D3DERR_INVALIDCALL
            );
            pp[8] = 1; // Windowed
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3DDevice9::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT2),
                S_OK
            );
            let sc = ctx.memory.read::<u32>(OUT2);
            assert_eq!(IDirect3DSwapChain9::Release(&mut ctx, sc), 0);
            // A fullscreen device: a windowed chain is refused too.
            lock().present_params[8] = 0;
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3DDevice9::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT2),
                D3DERR_INVALIDCALL
            );
            lock().present_params[8] = 1;
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 0);
        },
    );
}

/// A ps_3_0 that declares an input as POSITION0 is refused; POSITION1 or TEXCOORD0 is not
/// (Wine wined3d/shader.c shader_get_registers_used; tests/visual.c test_position_index's
/// ps_code_bad, ps_code and ps_code_2).
#[test]
fn ps_3_0_position0_input_is_refused() {
    in_own_process(
        concat!(module_path!(), "::ps_3_0_position0_input_is_refused"),
        || {
            let mut ctx = setup();
            unsafe { IDirect3DPixelShader9::VTABLE = crate::test_util::RET };
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d);
            let code = |usage: u32| -> [u32; 8] {
                [
                    0xffff_0300,
                    0x0200_001f,
                    usage,
                    0x900f_0000,
                    0x0200_0001,
                    0x800f_0800,
                    0x90e4_0000,
                    0x0000_ffff,
                ]
            };
            ctx.memory.write(A, code(0x8000_0000));
            assert_eq!(
                IDirect3DDevice9::CreatePixelShader(&mut ctx, dev, A, OUT2),
                D3DERR_INVALIDCALL
            );
            for usage in [0x8001_0000, 0x8000_0005] {
                ctx.memory.write(A, code(usage));
                assert_eq!(
                    IDirect3DDevice9::CreatePixelShader(&mut ctx, dev, A, OUT2),
                    S_OK
                );
                let ps = ctx.memory.read::<u32>(OUT2);
                assert_eq!(IDirect3DPixelShader9::Release(&mut ctx, ps), 0);
            }
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 0);
        },
    );
}

/// A render target or depth stencil texture lives in D3DPOOL_DEFAULT only and isn't DYNAMIC,
/// and no volume texture is either (Wine wined3d/resource.c wined3d_resource_init with
/// d3d9_private.h wined3daccess_from_d3dpool; d3d9/texture.c d3d9_texture_3d_init;
/// tests/device.c test_resource_access's volume texture rows).
#[test]
fn render_target_textures_need_the_default_pool() {
    in_own_process(
        concat!(
            module_path!(),
            "::render_target_textures_need_the_default_pool"
        ),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d);
            const DYNAMIC: u32 = 0x200;
            for (usage, pool) in [
                (D3DUSAGE_RENDERTARGET, 1),
                (D3DUSAGE_RENDERTARGET, D3DPOOL_SYSTEMMEM),
                (D3DUSAGE_RENDERTARGET, D3DPOOL_SCRATCH),
                (D3DUSAGE_RENDERTARGET | DYNAMIC, D3DPOOL_DEFAULT),
            ] {
                assert_eq!(
                    IDirect3DDevice9::CreateTexture(
                        &mut ctx,
                        dev,
                        16,
                        16,
                        1,
                        usage,
                        D3DFMT_X8R8G8B8,
                        pool,
                        OUT2,
                        0
                    ),
                    D3DERR_INVALIDCALL,
                    "usage {usage:#x} pool {pool}"
                );
            }
            for usage in [D3DUSAGE_RENDERTARGET, D3DUSAGE_DEPTHSTENCIL] {
                assert_eq!(
                    IDirect3DDevice9::CreateVolumeTexture(
                        &mut ctx,
                        dev,
                        16,
                        16,
                        16,
                        1,
                        usage,
                        D3DFMT_X8R8G8B8,
                        D3DPOOL_DEFAULT,
                        OUT2,
                        0
                    ),
                    D3DERR_INVALIDCALL
                );
            }
            assert_eq!(
                IDirect3DDevice9::CreateTexture(
                    &mut ctx,
                    dev,
                    16,
                    16,
                    1,
                    D3DUSAGE_RENDERTARGET,
                    D3DFMT_X8R8G8B8,
                    D3DPOOL_DEFAULT,
                    OUT2,
                    0
                ),
                S_OK
            );
            let t = ctx.memory.read::<u32>(OUT2);
            assert_eq!(IDirect3DTexture9::Release(&mut ctx, t), 0);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 0);
        },
    );
}

/// GetBackBuffer past the chains or the back buffers is D3DERR_INVALIDCALL: the device's
/// writes NULL, the swap chain's leaves the pointer (Wine tests/device.c test_swapchain
/// 1313-1318 and 1404-1405); nothing is taken, so the device ends with no references.
#[test]
fn back_buffers_past_the_count_are_refused() {
    in_own_process(
        concat!(module_path!(), "::back_buffers_past_the_count_are_refused"),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate9(&mut ctx, 32);
            let dev = device(&mut ctx, d3d);
            for (chain, index) in [(1, 0), (0, 1)] {
                ctx.memory.write::<u32>(OUT2, 0xdead_beef);
                assert_eq!(
                    IDirect3DDevice9::GetBackBuffer(&mut ctx, dev, chain, index, 0, OUT2),
                    D3DERR_INVALIDCALL
                );
                assert_eq!(ctx.memory.read::<u32>(OUT2), 0);
            }
            let mut pp = [0u32; 14];
            (pp[3], pp[6], pp[8]) = (1, 1, 1);
            ctx.memory.write(A, pp);
            assert_eq!(
                IDirect3DDevice9::CreateAdditionalSwapChain(&mut ctx, dev, A, OUT),
                S_OK
            );
            let sc = ctx.memory.read::<u32>(OUT);
            ctx.memory.write::<u32>(OUT2, 0xdead_beef);
            assert_eq!(
                IDirect3DSwapChain9::GetBackBuffer(&mut ctx, sc, 1, 0, OUT2),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT2), 0xdead_beef);
            assert_eq!(
                IDirect3DSwapChain9::GetBackBuffer(&mut ctx, sc, 0, 0, OUT2),
                S_OK
            );
            let bb = ctx.memory.read::<u32>(OUT2);
            IDirect3DSurface9::Release(&mut ctx, bb);
            assert_eq!(IDirect3DSwapChain9::Release(&mut ctx, sc), 0);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, dev), 0);
            assert_eq!(IDirect3D9::Release(&mut ctx, d3d), 0);
        },
    );
}

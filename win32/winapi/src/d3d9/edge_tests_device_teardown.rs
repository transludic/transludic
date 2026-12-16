//! What a device's teardown (its last Release, or a new CreateDevice replacing its state) lets
//! go of. Expected values from Wine's d3d9: dlls/d3d9/tests/device.c test_vidmem_accounting
//! starts from a fresh device's GetAvailableTextureMem after the earlier tests' devices are
//! gone, so neither a device's own surfaces (dlls/wined3d/swapchain.c swapchain_create_texture:
//! usage 0, no WINED3DUSAGE_VIDMEM_ACCOUNTING) nor what an earlier device kept bound may stay
//! counted (dlls/d3d9/device.c d3d9_device_Release; wined3d_stateblock_state_cleanup lets go of
//! the bindings and resource_cleanup gives the memory back); test_refcount: the device's
//! bindings don't count in the program's references, so the program's references keep an
//! object alive past the device. A new device's software vertex processing is FALSE (its
//! wined3d_device is calloc'd: dlls/wined3d/adapter_gl.c adapter_gl_create_device).

use super::*;
use crate::test_util::{context_with, in_own_process};

const A: u32 = 0x2000;
const OUT: u32 = 0x3000;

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
        IDirect3DVertexBuffer9::VTABLE = ret;
        IDirect3DVertexDeclaration9::VTABLE = ret;
        IDirect3DStateBlock9::VTABLE = ret;
    }
    ctx
}

/// A 64x64 windowed device with an automatic D24S8 depth buffer.
fn device(ctx: &mut Context, d3d: u32, focus: u32) -> u32 {
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8], pp[9], pp[10]) =
        (64, 64, D3DFMT_X8R8G8B8, 1, 1, 1, 1, D3DFMT_D24S8);
    ctx.memory.write(A, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, focus, 0x40, A, OUT),
        S_OK
    );
    ctx.memory.read::<u32>(OUT)
}

/// A 256x256 X8R8G8B8 D3DPOOL_DEFAULT texture (256 KB of video memory).
fn texture(ctx: &mut Context, dev: u32) -> u32 {
    let hr = IDirect3DDevice9::CreateTexture(
        ctx,
        dev,
        256,
        256,
        1,
        0,
        D3DFMT_X8R8G8B8,
        D3DPOOL_DEFAULT,
        OUT,
        0,
    );
    assert_eq!(hr, S_OK);
    ctx.memory.read::<u32>(OUT)
}

/// Direct3D and its host window.
fn d3d_and_window(ctx: &mut Context) -> (u32, u32) {
    let host = crate::user32::create_host_window("t", 64, 64);
    (Direct3DCreate9(ctx, 32), host.to_raw())
}

/// A device's back buffer and automatic depth buffer aren't counted, for the first device, a
/// second one made after it, and a third made while the second lives.
#[test]
fn own_surfaces_not_counted() {
    in_own_process(
        concat!(module_path!(), "::own_surfaces_not_counted"),
        || {
            let mut ctx = setup();
            let (d3d, window) = d3d_and_window(&mut ctx);
            let a = device(&mut ctx, d3d, window);
            assert_eq!(
                IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, a),
                VIDMEM_BYTES
            );
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, a), 0);
            let b = device(&mut ctx, d3d, window);
            assert_eq!(
                IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, b),
                VIDMEM_BYTES
            );
            let c = device(&mut ctx, d3d, window);
            assert_eq!(
                IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, c),
                VIDMEM_BYTES
            );
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, b), 0);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, c), 0);
        },
    );
}

/// A texture the program released while bound goes with the device's last Release: the next
/// device has the full video memory.
#[test]
fn bound_texture_goes_with_device() {
    in_own_process(
        concat!(module_path!(), "::bound_texture_goes_with_device"),
        || {
            let mut ctx = setup();
            let (d3d, window) = d3d_and_window(&mut ctx);
            let a = device(&mut ctx, d3d, window);
            let t = texture(&mut ctx, a);
            assert_eq!(IDirect3DDevice9::SetTexture(&mut ctx, a, 0, t), S_OK);
            assert_eq!(IDirect3DTexture9::Release(&mut ctx, t), 0);
            assert!(lock().objects.contains_key(&t), "bound: still alive");
            assert!(IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, a) < VIDMEM_BYTES);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, a), 0);
            assert!(!lock().objects.contains_key(&t), "gone with its device");
            let b = device(&mut ctx, d3d, window);
            assert_eq!(
                IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, b),
                VIDMEM_BYTES
            );
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, b), 0);
        },
    );
}

/// A new device made while the old one lives, then the old one released: a vertex buffer the
/// program released while bound to the old one is gone, a texture the program still holds
/// (bound too) stays until the program's last Release.
#[test]
fn bound_buffer_goes_when_next_device_made() {
    in_own_process(
        concat!(module_path!(), "::bound_buffer_goes_when_next_device_made"),
        || {
            let mut ctx = setup();
            let (d3d, window) = d3d_and_window(&mut ctx);
            let a = device(&mut ctx, d3d, window);
            let hr = IDirect3DDevice9::CreateVertexBuffer(
                &mut ctx,
                a,
                0x1_0000,
                0,
                0,
                D3DPOOL_DEFAULT,
                OUT,
                0,
            );
            assert_eq!(hr, S_OK);
            let vb = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DDevice9::SetStreamSource(&mut ctx, a, 0, vb, 0, 16),
                S_OK
            );
            assert_eq!(IDirect3DVertexBuffer9::Release(&mut ctx, vb), 0);
            let held = texture(&mut ctx, a);
            assert_eq!(IDirect3DDevice9::SetTexture(&mut ctx, a, 1, held), S_OK);
            // 256x256 X8R8G8B8: 256 KB.
            let held_size = 256 * 256 * 4;

            // Wine keeps them while device A lives; once A is gone too, they are as below. Here
            // the state is one for both devices, so B's CreateDevice lets go of A's bindings and
            // A's Release (no longer the current device) has none.
            let b = device(&mut ctx, d3d, window);
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, a), 0);
            assert!(
                !lock().objects.contains_key(&vb),
                "released while bound: gone"
            );
            assert!(lock().objects.contains_key(&held), "the program's: kept");
            assert_eq!(
                IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, b),
                VIDMEM_BYTES - held_size
            );
            assert_eq!(IDirect3DTexture9::Release(&mut ctx, held), 0);
            assert!(!lock().objects.contains_key(&held));
            assert_eq!(
                IDirect3DDevice9::GetAvailableTextureMem(&mut ctx, b),
                VIDMEM_BYTES
            );
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, b), 0);
        },
    );
}

/// SetSoftwareVertexProcessing(TRUE) on one device; the next device starts FALSE.
#[test]
fn software_vp_starts_false_on_new_device() {
    in_own_process(
        concat!(module_path!(), "::software_vp_starts_false_on_new_device"),
        || {
            let mut ctx = setup();
            let (d3d, window) = d3d_and_window(&mut ctx);
            let a = device(&mut ctx, d3d, window);
            assert_eq!(
                IDirect3DDevice9::SetSoftwareVertexProcessing(&mut ctx, a, 1),
                S_OK
            );
            assert_eq!(
                IDirect3DDevice9::GetSoftwareVertexProcessing(&mut ctx, a),
                1
            );
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, a), 0);
            let b = device(&mut ctx, d3d, window);
            assert_eq!(
                IDirect3DDevice9::GetSoftwareVertexProcessing(&mut ctx, b),
                0
            );
            assert_eq!(IDirect3DDevice9::Release(&mut ctx, b), 0);
        },
    );
}

/// SetStreamSource(NULL) on a stream never set ignores the caller's offset and stride: the
/// stream keeps the default 0 and 0 (Wine: dlls/d3d9/device.c d3d9_device_SetStreamSource
/// takes the stream's own offset and stride for a NULL buffer; the device's streams start
/// zeroed. No Wine check covers a fresh stream; tests/device.c test_set_stream_source checks
/// the kept values after a buffer was set).
#[test]
fn null_stream_keeps_default_offset_stride() {
    in_own_process(
        concat!(module_path!(), "::null_stream_keeps_default_offset_stride"),
        || {
            let mut ctx = setup();
            assert_eq!(
                IDirect3DDevice9::SetStreamSource(&mut ctx, 0, 1, 0, 8, 16),
                S_OK
            );
            let (pvb, off, stride) = (0x3100, 0x3104, 0x3108);
            ctx.memory.write::<[u32; 3]>(pvb, [!0; 3]);
            assert_eq!(
                IDirect3DDevice9::GetStreamSource(&mut ctx, 0, 1, pvb, off, stride),
                S_OK
            );
            assert_eq!(ctx.memory.read::<[u32; 3]>(pvb), [0, 0, 0]);
        },
    );
}

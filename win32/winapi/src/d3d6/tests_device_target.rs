//! Direct3D 6 device and primary details the review of main found (ddtlj): a lone primary has
//! no DDSCAPS_FRONTBUFFER; the device holds a reference on its render target; GetRenderTarget
//! refuses a NULL out; a Z buffer of another size can't be attached.
// Expected values: Wine's tests/ddraw4.c test_primary_caps and test_surface_attachment
// (todo_wine rows: Windows' answer); the device's reference on its target from Wine's
// dlls/ddraw/device.c (d3d_device_init, d3d_device_set_render_target), which no test row checks.

use super::*;
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2000;
const OUT: u32 = 0x2100;

fn surface(ctx: &mut Context, flags: u32, caps: u32, w: u32, h: u32, back: u32) -> u32 {
    ctx.memory[DESC..][..124].fill(0);
    ctx.memory.write::<[u32; 4]>(DESC, [124, flags, h, w]);
    ctx.memory.write::<u32>(DESC + 20, back);
    ctx.memory.write::<u32>(DESC + 104, caps);
    create_surface(ctx, DESC).expect("CreateSurface")
}

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
    unsafe {
        IDirectDrawSurface4::VTABLE = 0x8300;
        IDirect3DDevice3::VTABLE = 0x8400;
    }
    ctx
}

const CAPS_WH: u32 = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT;

/// Wine's tests/ddraw4.c test_primary_caps, its DD_OK rows: a lone primary is
/// VISIBLE|PRIMARYSURFACE (no DDSCAPS_FRONTBUFFER); a flipping one with a back buffer adds
/// FRONTBUFFER|FLIP|COMPLEX. Compared without the placement bits, as its check is.
#[test]
fn lone_primary_has_no_frontbuffer() {
    in_own_process(
        concat!(module_path!(), "::lone_primary_has_no_frontbuffer"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let placement = DDSCAPS_LOCALVIDMEM | DDSCAPS_VIDEOMEMORY | DDSCAPS_SYSTEMMEMORY;
            let caps = |s: u32| surf(s).map_or(0, |s| s.caps) & !placement;
            let p = surface(ctx, DDSD_CAPS, DDSCAPS_PRIMARYSURFACE, 0, 0, 0);
            assert_eq!(caps(p), DDSCAPS_VISIBLE | DDSCAPS_PRIMARYSURFACE);
            while lock().surfaces.contains_key(&p) {
                surface_release(ctx, p);
            }
            let p = surface(
                ctx,
                DDSD_CAPS | DDSD_BACKBUFFERCOUNT,
                DDSCAPS_PRIMARYSURFACE | DDSCAPS_COMPLEX | DDSCAPS_FLIP,
                0,
                0,
                1,
            );
            assert_eq!(
                caps(p),
                DDSCAPS_VISIBLE
                    | DDSCAPS_PRIMARYSURFACE
                    | DDSCAPS_FRONTBUFFER
                    | DDSCAPS_FLIP
                    | DDSCAPS_COMPLEX
            );
        },
    );
}

/// Wine's d3d_device_init / d3d_device_set_render_target: the device holds a reference on
/// its target, moved on SetRenderTarget and dropped with the device's last reference;
/// d3d_device3_GetRenderTarget: a NULL out is DDERR_INVALIDPARAMS.
#[test]
fn device_holds_its_render_target() {
    in_own_process(
        concat!(module_path!(), "::device_holds_its_render_target"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let caps = DDSCAPS_OFFSCREENPLAIN | DDSCAPS_3DDEVICE;
            let (a, b) = (
                surface(ctx, CAPS_WH, caps, 64, 64, 0),
                surface(ctx, CAPS_WH, caps, 64, 64, 0),
            );
            let refs = |s: u32| surf(s).map_or(0, |x| x.refs);
            assert_eq!(IDirect3D3::CreateDevice(ctx, 0, 0, a, OUT, 0), DD_OK);
            let dev = ctx.memory.read::<u32>(OUT);
            assert_eq!(refs(a), 2, "the device's reference on its target");
            assert_eq!(
                IDirect3DDevice3::GetRenderTarget(ctx, dev, 0),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(IDirect3DDevice3::SetRenderTarget(ctx, dev, b, 0), DD_OK);
            assert_eq!((refs(a), refs(b)), (1, 2));
            assert_eq!(IDirect3DDevice3::Release(ctx, dev), 0);
            assert_eq!(refs(b), 1, "released with the device");
        },
    );
}

/// tests/ddraw4.c test_surface_attachment: depth buffers of 32x32 and 128x128 on a 64x64
/// target are DDERR_CANNOTATTACHSURFACE (todo_wine: Windows'), the 64x64 one attaches.
#[test]
fn z_buffer_of_another_size_is_refused() {
    in_own_process(
        concat!(module_path!(), "::z_buffer_of_another_size_is_refused"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let t = surface(
                ctx,
                CAPS_WH,
                DDSCAPS_OFFSCREENPLAIN | DDSCAPS_3DDEVICE,
                64,
                64,
                0,
            );
            for (w, want) in [
                (32, DDERR_CANNOTATTACHSURFACE),
                (128, DDERR_CANNOTATTACHSURFACE),
                (64, DD_OK),
            ] {
                let z = surface(ctx, CAPS_WH, DDSCAPS_ZBUFFER, w, w, 0);
                assert_eq!(
                    IDirectDrawSurface4::AddAttachedSurface(ctx, t, z),
                    want,
                    "{w}x{w}"
                );
            }
        },
    );
}

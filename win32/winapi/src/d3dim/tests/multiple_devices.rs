//! Each device has its own render states (Wine: a state block per d3d_device; ported from
//! Wine's dlls/ddraw/tests/ddraw2.c test_multiple_devices 16905-16917 and its draws at
//! 17004-17024): two devices on one render target and a third on another DirectDraw object.
// provenance: clean (expected values from Wine's ddraw2.c test_multiple_devices)

use super::*;

const RS_ZENABLE: u32 = 7;
const RS_ALPHATESTENABLE: u32 = 15;
const RS_ALPHAREF: u32 = 24;
const RS_ALPHAFUNC: u32 = 25;
const RS_ALPHABLENDENABLE: u32 = 27;
const CMP_LESS: u32 = 2;

fn get(ctx: &mut Context, dev: u32, state: u32) -> u32 {
    w32(ctx, MISC, 0xdead_beef);
    assert_eq!(
        IDirect3DDevice2::GetRenderState(ctx, dev, state, MISC),
        0,
        "GetRenderState {state}"
    );
    r32(ctx, MISC)
}

fn set(ctx: &mut Context, dev: u32, state: u32, v: u32) {
    assert_eq!(
        IDirect3DDevice2::SetRenderState(ctx, dev, state, v),
        0,
        "SetRenderState {state}"
    );
}

/// A 64x64 viewport made current on `dev` (as bridge_device's).
fn viewport_on(ctx: &mut Context, dd: u32, dev: u32) -> u32 {
    let iid = set_iid(ctx, "IID_IDirect3D2");
    IDirectDraw::QueryInterface(ctx, dd, iid, OUT);
    let d3d2 = r32(ctx, OUT);
    IDirect3D2::CreateViewport(ctx, d3d2, OUT, 0);
    let vp = r32(ctx, OUT);
    IDirect3DDevice2::AddViewport(ctx, dev, vp);
    fill(ctx, V, 44, 0);
    w32(ctx, V, 44);
    w32(ctx, V + 12, 64);
    w32(ctx, V + 16, 64);
    for (i, x) in [32.0f32, 32.0, 1.0, 1.0, 0.0, 1.0].iter().enumerate() {
        wf(ctx, V + 20 + 4 * i as u32, *x);
    }
    IDirect3DViewport3::SetViewport(ctx, vp, V);
    IDirect3DDevice2::SetCurrentViewport(ctx, dev, vp);
    vp
}

/// Clear `vp` to black, draw a half-transparent blue triangle with `dev`, and read (10, 10).
fn draw_and_read(ctx: &mut Context, dev: u32, vp: u32, rt: u32) -> u16 {
    clear_rt(ctx, vp);
    let blue = 0x8000_00ff;
    put_verts(
        ctx,
        VERTS,
        &[
            [f(0.0), f(0.0), f(0.5), f(1.0), blue, 0, 0, 0],
            [f(60.0), f(0.0), f(0.5), f(1.0), blue, 0, 0, 0],
            [f(0.0), f(60.0), f(0.5), f(1.0), blue, 0, 0, 0],
        ],
    );
    IDirect3DDevice2::BeginScene(ctx, dev);
    // D3DPT_TRIANGLELIST, D3DVT_TLVERTEX
    assert_eq!(
        IDirect3DDevice2::DrawPrimitive(ctx, dev, 4, 3, VERTS, 3, 0),
        0
    );
    IDirect3DDevice2::EndScene(ctx, dev);
    fill(ctx, DESC, 108, 0);
    w32(ctx, DESC, 108);
    assert_eq!(IDirectDrawSurface::Lock(ctx, rt, 0, DESC, 1, 0) as u32, 0);
    let (pitch, bits) = (r32(ctx, DESC + 16), r32(ctx, DESC + 36));
    let px = ctx.memory.read::<u16>(bits + 10 * pitch + 20);
    IDirectDrawSurface::Unlock(ctx, rt, 0);
    px
}

#[test]
fn render_states_are_per_device() {
    in_own_process(
        concat!(module_path!(), "::render_states_are_per_device"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            DirectDrawCreate(ctx, 0, OUT, 0);
            let dd = r32(ctx, OUT);
            IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8);
            let (device, rt, vp) = bridge_device(ctx, dd, None);
            // device2: a second device on the same render target.
            let iid = set_iid(ctx, "IID_IDirect3D2");
            IDirectDraw::QueryInterface(ctx, dd, iid, OUT);
            let d3d2 = r32(ctx, OUT);
            let hal = set_iid(ctx, "IID_IDirect3DHALDevice");
            assert_eq!(IDirect3D2::CreateDevice(ctx, d3d2, hal, rt, OUT), 0);
            let device2 = r32(ctx, OUT);
            let vp2 = viewport_on(ctx, dd, device2);
            // device3: on a second DirectDraw object.
            DirectDrawCreate(ctx, 0, OUT, 0);
            let dd2 = r32(ctx, OUT);
            IDirectDraw::SetCooperativeLevel(ctx, dd2, 1, 8);
            let (device3, _, _) = bridge_device(ctx, dd2, None);

            // ddraw2.c 16905-16917.
            for d in [device, device2, device3] {
                set(ctx, d, RS_ALPHABLENDENABLE, 0);
            }
            set(ctx, device, RS_ALPHABLENDENABLE, 1);
            assert_eq!(get(ctx, device, RS_ALPHABLENDENABLE), 1);
            assert_eq!(get(ctx, device2, RS_ALPHABLENDENABLE), 0);
            assert_eq!(get(ctx, device3, RS_ALPHABLENDENABLE), 0);

            // ddraw2.c 16972-17024: device2's alpha test drops the half-transparent quad;
            // device's (no alpha test) draws it, before and after device2 drew.
            set(ctx, device, RS_ZENABLE, 0);
            set(ctx, device, RS_ALPHABLENDENABLE, 0);
            set(ctx, device2, RS_ZENABLE, 0);
            set(ctx, device2, RS_ALPHABLENDENABLE, 0);
            set(ctx, device2, RS_ALPHATESTENABLE, 1);
            set(ctx, device2, RS_ALPHAFUNC, CMP_LESS);
            set(ctx, device2, RS_ALPHAREF, 0x70);
            assert_eq!(draw_and_read(ctx, device, vp, rt), 0x001f, "device: blue");
            assert_eq!(
                draw_and_read(ctx, device2, vp2, rt),
                0,
                "device2: alpha-tested out"
            );
            assert_eq!(
                draw_and_read(ctx, device, vp, rt),
                0x001f,
                "device again: blue"
            );
            assert_eq!(get(ctx, device2, RS_ALPHATESTENABLE), 1);
            assert_eq!(get(ctx, device, RS_ALPHATESTENABLE), 0);
        },
    );
}

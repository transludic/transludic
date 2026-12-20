//! IDirect3DDevice3's light states, transforms and clip status as Wine's dlls/ddraw/device.c
//! (d3d_device3_GetLightState/SetLightState, d3d_device3_GetTransform/MultiplyTransform,
//! d3d_device7_GetClipStatus/SetClipStatus). Expected values: Wine's dlls/ddraw/tests/ddraw4.c
//! test_lighting_interface_versions-style rows (10024-10034: MATERIAL starts 0, takes a
//! material's handle, and 0 again; 5265: AMBIENT 0xff008000), the rest from Wine's checks
//! (a type outside 1..=8 or no out pointer is DDERR_INVALIDPARAMS, COLORMODEL reads
//! D3DCOLOR_RGB, multiply_matrix's order, the clip status a stub fills from the viewport).

use super::*;
use crate::test_util::{context, in_own_process};

const OUT: u32 = 0x2000;
const MAT: u32 = 0x2100;

fn setup() -> Context {
    let ctx = context();
    *d3d9::lock().render_states = vec![0; 256];
    ctx
}

fn get(ctx: &mut Context, t: u32) -> u32 {
    assert_eq!(
        IDirect3DDevice3::GetLightState(ctx, 0, t, OUT),
        DD_OK,
        "type {t}"
    );
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn light_states_as_wine() {
    in_own_process(concat!(module_path!(), "::light_states_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        for t in [0, 9, 0x7fff_ffff] {
            assert_eq!(
                IDirect3DDevice3::GetLightState(ctx, 0, t, OUT),
                DDERR_INVALIDPARAMS
            );
            assert_eq!(
                IDirect3DDevice3::SetLightState(ctx, 0, t, 0),
                DDERR_INVALIDPARAMS
            );
        }
        assert_eq!(
            IDirect3DDevice3::GetLightState(ctx, 0, 2, 0),
            DDERR_INVALIDPARAMS
        );
        // ddraw4.c 10024-10034: MATERIAL.
        let handle = 0x4440;
        // A D3DMATERIAL: dwSize, diffuse, ambient, specular, emissive (RGBA each), power.
        let mut mat = [0u32; 20];
        mat[0] = 80;
        for i in 1..18 {
            mat[i] = (i as f32 * 0.5).to_bits();
        }
        lock().materials.insert(handle, mat);
        assert_eq!(get(ctx, 1), 0);
        assert_eq!(IDirect3DDevice3::SetLightState(ctx, 0, 1, handle), DD_OK);
        assert_eq!(get(ctx, 1), handle);
        // material_activate: the device's material is the handle's.
        let want: Vec<f32> = (1..18).map(|i| i as f32 * 0.5).collect();
        assert_eq!(d3d9::lock().material.to_vec(), want);
        assert_eq!(IDirect3DDevice3::SetLightState(ctx, 0, 1, 0), DD_OK);
        assert_eq!(get(ctx, 1), 0);
        // A handle no material has: DDERR_INVALIDPARAMS, the state unchanged.
        assert_eq!(
            IDirect3DDevice3::SetLightState(ctx, 0, 1, 0x7770),
            DDERR_INVALIDPARAMS
        );
        assert_eq!(get(ctx, 1), 0);
        // COLORMODEL: always D3DCOLOR_RGB; MONO and RGB are taken, anything else isn't.
        assert_eq!(get(ctx, 3), 2);
        assert_eq!(IDirect3DDevice3::SetLightState(ctx, 0, 3, 2), DD_OK);
        assert_eq!(IDirect3DDevice3::SetLightState(ctx, 0, 3, 1), DD_OK);
        assert_eq!(
            IDirect3DDevice3::SetLightState(ctx, 0, 3, 3),
            DDERR_INVALIDPARAMS
        );
        assert_eq!(get(ctx, 3), 2);
        // ddraw4.c 5265: AMBIENT; the others are render states too.
        for (t, v) in [
            (2, 0xff00_8000),
            (4, 3),
            (5, 0x3f80_0000),
            (6, 0x4000_0000),
            (7, 7),
            (8, 1),
        ] {
            assert_eq!(IDirect3DDevice3::SetLightState(ctx, 0, t, v), DD_OK);
            assert_eq!(get(ctx, t), v, "type {t}");
        }
        assert_eq!(d3d9::lock().render_states[139], 0xff00_8000); // D3DRENDERSTATE_AMBIENT
    });
}

fn write_matrix(ctx: &mut Context, at: u32, m: [f32; 16]) {
    ctx.memory.write::<[u32; 16]>(at, m.map(f32::to_bits));
}

fn read_matrix(ctx: &Context, at: u32) -> [f32; 16] {
    ctx.memory.read::<[u32; 16]>(at).map(f32::from_bits)
}

#[test]
fn transforms_as_wine() {
    in_own_process(concat!(module_path!(), "::transforms_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        // No matrix: DDERR_INVALIDPARAMS.
        assert_eq!(
            IDirect3DDevice3::GetTransform(ctx, 0, 1, 0),
            DDERR_INVALIDPARAMS
        );
        let scale = [
            2., 0., 0., 0., 0., 2., 0., 0., 0., 0., 2., 0., 0., 0., 0., 1.,
        ];
        let translate = [
            1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 3., 4., 5., 1.,
        ];
        for state in [1, 2, 3] {
            // WORLD, VIEW, PROJECTION
            write_matrix(ctx, MAT, scale);
            assert_eq!(IDirect3DDevice3::SetTransform(ctx, 0, state, MAT), DD_OK);
            write_matrix(ctx, MAT, translate);
            assert_eq!(
                IDirect3DDevice3::MultiplyTransform(ctx, 0, state, MAT),
                DD_OK
            );
            assert_eq!(IDirect3DDevice3::GetTransform(ctx, 0, state, OUT), DD_OK);
            // multiply_matrix(mat, mat, matrix): the new matrix times the old one, so the
            // translation row is scaled.
            let m = read_matrix(ctx, OUT);
            assert_eq!(&m[12..], &[6., 8., 10., 1.], "state {state}");
            assert_eq!(m[0], 2.);
        }
    });
}

#[test]
fn clip_status_as_wine() {
    in_own_process(concat!(module_path!(), "::clip_status_as_wine"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        d3d9::lock().viewport = [10, 20, 100, 50, 0, 0x3f80_0000];
        ctx.memory.write::<[u32; 8]>(OUT, [0xdead; 8]);
        assert_eq!(IDirect3DDevice3::SetClipStatus(ctx, 0, OUT), DD_OK);
        assert_eq!(IDirect3DDevice3::GetClipStatus(ctx, 0, OUT), DD_OK);
        let f = |v: f32| v.to_bits();
        assert_eq!(
            ctx.memory.read::<[u32; 8]>(OUT),
            [2, 0, f(10.), f(110.), f(20.), f(70.), f(0.), f(0.)]
        );
        // A viewport at the top of the range doesn't overflow (the sums are floats).
        d3d9::lock().viewport = [u32::MAX, u32::MAX, u32::MAX, u32::MAX, 0, 0];
        assert_eq!(IDirect3DDevice3::GetClipStatus(ctx, 0, OUT), DD_OK);
    });
}

#[test]
fn begin_is_refused_and_logged() {
    in_own_process(
        concat!(module_path!(), "::begin_is_refused_and_logged"),
        || {
            let mut ctx = setup();
            // Begin/Vertex/End: Wine records the primitive; here it's a faked! refusal.
            assert_eq!(
                IDirect3DDevice3::Begin(&mut ctx, 0, 4, 0x144, 0),
                DDERR_UNSUPPORTED
            );
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, what, n)| *area == "d3d6"
                        && what.starts_with("Begin/Vertex/End")
                        && *n > 0)
            );
        },
    );
}

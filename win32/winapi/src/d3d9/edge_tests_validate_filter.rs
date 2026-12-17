//! ValidateDevice's non-filterable texture rule, SetPaletteEntries' alpha refusal and
//! CreateRenderTarget's format refusals (d3d9wl review). Expected values from Wine:
//! dlls/wined3d/device.c wined3d_device_validate_device and dlls/d3d9/tests/device.c
//! test_filter (A32B32G32R32F with a linear filter: E_FAIL), test_set_palette (peFlags other
//! than 0xff without D3DPTEXTURECAPS_ALPHAPALETTE: D3DERR_INVALIDCALL) and
//! test_resource_access (a depth format as a render target: D3DERR_INVALIDCALL).

use super::*;
use crate::test_util::{context, in_own_process};

const E_FAIL: u32 = 0x8000_4005;
const LINEAR: u32 = 2;
const POINT: u32 = 1;
/// D3DPOOL_MANAGED.
const MANAGED: u32 = 1;

/// ValidateDevice with texture format `format` bound at stage 0 and `filter` as its mag/min
/// filter (mip none).
fn validate_with(format: u32, filter: u32) -> u32 {
    let mut ctx = context();
    reset_states(&mut lock(), false, 64, 64);
    let tex = 0x9100_0001;
    {
        let mut st = lock();
        st.objects
            .insert(tex, surface(16, 16, format, 0, MANAGED, 0));
        st.textures.insert(0, tex);
    }
    use IDirect3DDevice9 as D;
    assert_eq!(D::SetSamplerState(&mut ctx, 0, 0, 5, filter), S_OK);
    assert_eq!(D::SetSamplerState(&mut ctx, 0, 0, 6, filter), S_OK);
    assert_eq!(D::SetSamplerState(&mut ctx, 0, 0, 7, 0), S_OK);
    let hr = D::ValidateDevice(&mut ctx, 0, 0);
    let mut st = lock();
    st.textures.remove(&0);
    st.objects.remove(&tex);
    hr
}

#[test]
fn validate_device_non_filterable_texture() {
    in_own_process(
        concat!(module_path!(), "::validate_device_non_filterable_texture"),
        || {
            const A32B32G32R32F: u32 = 116;
            const D24S8: u32 = 75;
            // test_filter: A32B32G32R32F isn't filterable (GL backend), linear is E_FAIL.
            assert_eq!(validate_with(A32B32G32R32F, LINEAR), E_FAIL);
            assert_eq!(validate_with(A32B32G32R32F, POINT), S_OK);
            // A filterable format and a depth texture (a shadow map, sampled with linear
            // filtering: Wine filters D24S8) validate.
            assert_eq!(validate_with(D3DFMT_A8R8G8B8, LINEAR), S_OK);
            assert_eq!(validate_with(D24S8, LINEAR), S_OK);
        },
    );
}

#[test]
fn set_palette_entries_alpha_refused() {
    in_own_process(
        concat!(module_path!(), "::set_palette_entries_alpha_refused"),
        || {
            let mut ctx = context();
            let pal = 0x4000;
            for i in 0..256u32 {
                ctx.memory
                    .write::<[u8; 4]>(pal + 4 * i, [i as u8, i as u8, i as u8, 0xff]);
            }
            use IDirect3DDevice9 as D;
            assert_eq!(D::SetPaletteEntries(&mut ctx, 0, 0, pal), S_OK);
            ctx.memory.write::<[u8; 4]>(pal + 4 * 7, [7, 7, 7, 7]);
            assert_eq!(
                D::SetPaletteEntries(&mut ctx, 0, 0, pal),
                D3DERR_INVALIDCALL
            );
        },
    );
}

#[test]
fn create_render_target_format_refusals() {
    in_own_process(
        concat!(module_path!(), "::create_render_target_format_refusals"),
        || {
            const D24S8: u32 = 75;
            let mut ctx = context();
            let out = 0x5000;
            use IDirect3DDevice9 as D;
            let rt = |ctx: &mut Context, f: u32| {
                D::CreateRenderTarget(ctx, 0, 16, 16, f, 0, 0, 0, out, 0)
            };
            assert_eq!(rt(&mut ctx, D24S8), D3DERR_INVALIDCALL);
            assert_eq!(rt(&mut ctx, fmt::INTZ), D3DERR_INVALIDCALL);
            assert!(
                crate::faked::snapshot()
                    .iter()
                    .any(|&(_, area, w, n)| area == "d3d9"
                        && w.contains("NULL/INTZ FOURCC render target refused")
                        && n > 0)
            );
        },
    );
}

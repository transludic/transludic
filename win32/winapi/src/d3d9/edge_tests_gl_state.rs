//! The GL backend's fixed state: the stencil reference and the viewport's depth range, drawn on
//! the real GL backend (EGL surfaceless; skipped without one).

use super::*;
use crate::test_util::in_own_process;

const W: u32 = 64;
const H: u32 = 48;
const GREEN: u32 = 0x0000_ff00;

/// A 64x48 device with a D24S8 auto depth-stencil buffer and its back buffer, lighting and
/// culling off.
fn device(ctx: &mut Context) -> (u32, u32) {
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0xd_0000);
    unsafe {
        IDirect3D9::VTABLE = 0x7200;
        IDirect3DDevice9::VTABLE = 0x7204;
        IDirect3DSurface9::VTABLE = 0x7208;
        IDirect3DSwapChain9::VTABLE = 0x720c;
        let ret = crate::test_util::RET;
        IDirect3DVertexDeclaration9::VTABLE = ret;
        IDirect3DVertexShader9::VTABLE = ret;
        IDirect3DPixelShader9::VTABLE = ret;
        IDirect3DVertexBuffer9::VTABLE = ret;
        IDirect3DIndexBuffer9::VTABLE = ret;
        IDirect3DStateBlock9::VTABLE = ret;
    }
    let host = crate::user32::create_host_window("t", W, H);
    let d3d = Direct3DCreate9(ctx, 32);
    const A: u32 = 0x2000;
    const OUT: u32 = 0x5000;
    // D3DPRESENT_PARAMETERS: size, format, one buffer, DISCARD, windowed, an auto D24S8.
    let mut pp = [0u32; 14];
    (pp[0], pp[1], pp[2], pp[3], pp[6], pp[8]) = (W, H, D3DFMT_X8R8G8B8, 1, 1, 1);
    (pp[9], pp[10]) = (1, 75);
    ctx.memory.write(A, pp);
    assert_eq!(
        IDirect3D9::CreateDevice(ctx, d3d, 0, 1, host.to_raw(), 0x40, A, OUT),
        S_OK
    );
    let dev = ctx.memory.read::<u32>(OUT);
    assert_eq!(
        IDirect3DDevice9::GetBackBuffer(ctx, dev, 0, 0, 0, OUT),
        S_OK
    );
    let backbuffer = ctx.memory.read::<u32>(OUT);
    set(ctx, dev, 137, 0); // LIGHTING
    set(ctx, dev, 22, 1); // CULLMODE: none
    assert_eq!(IDirect3DDevice9::SetFVF(ctx, dev, 0x42), S_OK); // XYZ | DIFFUSE
    (dev, backbuffer)
}

fn set(ctx: &mut Context, dev: u32, state: u32, value: u32) {
    assert_eq!(
        IDirect3DDevice9::SetRenderState(ctx, dev, state, value),
        S_OK
    );
}

/// A full-target quad at depth `z` in `color`, drawn with DrawPrimitiveUP.
fn quad(ctx: &mut Context, dev: u32, z: f32, color: u32) {
    const VERTS: u32 = 0x6000;
    let mut bytes = Vec::new();
    for (x, y) in [(-1.0f32, -1.0f32), (-1.0, 1.0), (1.0, -1.0), (1.0, 1.0)] {
        for f in [x, y, z] {
            bytes.extend_from_slice(&f.to_le_bytes());
        }
        bytes.extend_from_slice(&color.to_le_bytes());
    }
    assert!(crate::guest::write_bytes(&mut ctx.memory, VERTS, &bytes));
    assert_eq!(IDirect3DDevice9::BeginScene(ctx, dev), S_OK);
    assert_eq!(
        IDirect3DDevice9::DrawPrimitiveUP(ctx, dev, 5, 2, VERTS, 16),
        S_OK
    );
    assert_eq!(IDirect3DDevice9::EndScene(ctx, dev), S_OK);
}

/// The back buffer's centre pixel, 0x00RRGGBB.
fn centre(ctx: &mut Context, backbuffer: u32) -> u32 {
    let px = backend::read_rgba(ctx, &mut lock(), backbuffer).expect("read back");
    let p = &px[(((H / 2) * W + W / 2) * 4) as usize..][..3];
    (p[0] as u32) << 16 | (p[1] as u32) << 8 | p[2] as u32
}

/// D3DRS_STENCILREF takes the stencil buffer's bits of the reference: a reference past them
/// compares (and replaces) with its low bits. Wine masks it with the depth-stencil format's
/// stencil size (dlls/wined3d/ffp_gl.c state_stencil); GL would clamp it to 255 instead.
/// Ported from Wine's d3d9 visual.c stencil_cull_test: its 2nd pass compares references of
/// 0x0000ff00 | i with the stencil values the 1st pass left (10663-10700), and its reference
/// truncation pass replaces with 0x1cc and then tests LESS with 0xdb under mask 0x0f.
#[test]
fn stencil_reference_masked() {
    in_own_process(
        concat!(module_path!(), "::stencil_reference_masked"),
        || {
            if super::gltest::context().is_none() {
                return;
            }
            let mut ctx = crate::test_util::context_with(0x10_0000);
            let (dev, backbuffer) = device(&mut ctx);
            let clear = |ctx: &mut Context, flags: u32| {
                assert_eq!(
                    IDirect3DDevice9::Clear(ctx, dev, 0, 0, flags, 0xff00_0000, 1.0, 0),
                    S_OK
                );
            };
            set(&mut ctx, dev, 7, 0); // ZENABLE
            set(&mut ctx, dev, 52, 1); // STENCILENABLE
            set(&mut ctx, dev, 53, 1); // STENCILFAIL: keep
            set(&mut ctx, dev, 54, 1); // STENCILZFAIL: keep
            set(&mut ctx, dev, 59, 0xff); // STENCILWRITEMASK

            // The 1st pass leaves 3; the 2nd draws where 0xff03 (3 in the stencil's bits) equals it.
            clear(&mut ctx, 1 | 4);
            set(&mut ctx, dev, 56, 8); // STENCILFUNC: always
            set(&mut ctx, dev, 55, 3); // STENCILPASS: replace
            set(&mut ctx, dev, 57, 3); // STENCILREF
            set(&mut ctx, dev, 58, 0xff); // STENCILMASK
            quad(&mut ctx, dev, 0.5, 0xff00_0000);
            set(&mut ctx, dev, 56, 3); // STENCILFUNC: equal
            set(&mut ctx, dev, 55, 1); // STENCILPASS: keep
            set(&mut ctx, dev, 57, 0x0000_ff03);
            quad(&mut ctx, dev, 0.5, 0xff00_ff00);
            assert_eq!(
                centre(&mut ctx, backbuffer),
                GREEN,
                "reference 0xff03, stencil 3"
            );

            // Reference truncation: replacing with 0x1cc stores 0xcc.
            clear(&mut ctx, 1 | 4);
            set(&mut ctx, dev, 56, 8); // always
            set(&mut ctx, dev, 55, 3); // replace
            set(&mut ctx, dev, 57, 0x1cc);
            set(&mut ctx, dev, 58, 0);
            quad(&mut ctx, dev, 0.5, 0xff00_0000);
            // Wine's check: 0xdb & 0x0f (0xb) is LESS than 0xcc & 0x0f (0xc).
            clear(&mut ctx, 1);
            set(&mut ctx, dev, 55, 1); // keep
            set(&mut ctx, dev, 56, 2); // less
            set(&mut ctx, dev, 57, 0xdb);
            set(&mut ctx, dev, 58, 0x0f);
            quad(&mut ctx, dev, 0.5, 0xff00_ff00);
            assert_eq!(
                centre(&mut ctx, backbuffer),
                GREEN,
                "0xdb LESS 0x1cc, mask 0x0f"
            );
            // And all eight bits stored are 0xcc (wined3d's mask of the 8-bit stencil, not GL's
            // clamp to 0xff).
            clear(&mut ctx, 1);
            set(&mut ctx, dev, 56, 3); // equal
            set(&mut ctx, dev, 57, 0xcc);
            set(&mut ctx, dev, 58, 0xff);
            quad(&mut ctx, dev, 0.5, 0xff00_ff00);
            assert_eq!(
                centre(&mut ctx, backbuffer),
                GREEN,
                "stencil 0xcc after 0x1cc"
            );
        },
    );
}

/// A viewport's MaxZ below MinZ + 0.001 draws with MaxZ = MinZ + 0.001 (wined3d
/// wined3d_viewport_get_z_range, "derived from tests"). Ported from Wine's d3d9 visual.c
/// test_viewport (14094): viewport MinZ 0.5, MaxZ 0.0 puts a z = 1.0 quad at depth 0.501,
/// GREATER than 0.501 - 0.0001 and LESS than 0.501 + 0.0001; MinZ = MaxZ = 0 puts it at 0.001.
#[test]
fn viewport_max_z_clamped() {
    in_own_process(concat!(module_path!(), "::viewport_max_z_clamped"), || {
        if super::gltest::context().is_none() {
            return;
        }
        let mut ctx = crate::test_util::context_with(0x10_0000);
        let (dev, backbuffer) = device(&mut ctx);
        const VP: u32 = 0x6100;
        const Z_EPS: f32 = 0.0001;
        for (minz, maxz, expected_z) in [(0.0f32, 0.0f32, 0.001f32), (0.5, 0.0, 0.501)] {
            ctx.memory
                .write(VP, [0, 0, W, H, minz.to_bits(), maxz.to_bits()]);
            for (zfunc, clear_z) in [(5, expected_z - Z_EPS), (2, expected_z + Z_EPS)] {
                assert_eq!(
                    IDirect3DDevice9::Clear(&mut ctx, dev, 0, 0, 1 | 2, 0xff00_0000, clear_z, 0),
                    S_OK
                );
                assert_eq!(IDirect3DDevice9::SetViewport(&mut ctx, dev, VP), S_OK);
                set(&mut ctx, dev, 23, zfunc); // ZFUNC: greater, then less
                quad(&mut ctx, dev, 1.0, 0xff00_ff00);
                assert_eq!(
                    centre(&mut ctx, backbuffer),
                    GREEN,
                    "viewport z {minz}-{maxz}, ZFUNC {zfunc} against {clear_z}"
                );
            }
        }
    });
}

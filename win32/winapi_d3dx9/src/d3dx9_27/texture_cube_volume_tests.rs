// SPDX-License-Identifier: Apache-2.0
// provenance: wine-data dlls/d3dx9_36/tests/texture.c test_D3DXFillVolumeTexture/fillfunc_volume, test_D3DXCheckCubeTextureRequirements
// Expected values from Wine's tests (facts); the tests are this project's.

//! D3DXCreateCubeTexture and D3DXFillVolumeTexture (issue 1945, Crysis imports both from
//! d3dx9_34), against Wine's dlls/d3dx9_36/tests/texture.c (wine-12.0-rc1):
//! test_D3DXFillVolumeTexture's fillfunc_volume texels (A8R8G8B8 mip chain and A1R5G5B5), and
//! test_D3DXCheckCubeTextureRequirements' sizes and level counts through D3DXCreateCubeTexture.

use super::image_tests::big_context;
use super::*;
use crate::d3d9::{self, IDirect3DDevice9};
use crate::test_util::in_own_process;
use runtime::Context;

/// Any non-NULL device: winapi's d3d9 methods don't look at it.
const DEV: u32 = 0x77;
const OUT: u32 = 0x3000;
const D3DFMT_A8R8G8B8: u32 = 21;
const D3DFMT_A1R5G5B5: u32 = 25;
const DXT1: u32 = u32::from_le_bytes(*b"DXT1");
const MANAGED: u32 = 1;

fn out(ctx: &Context) -> u32 {
    ctx.memory.read(OUT)
}

fn obj(h: u32) -> d3d9::Object {
    d3d9::lock().objects.get(&h).cloned().unwrap_or_default()
}

/// A level's bytes (`bytes` of them) from its guest copy.
fn level_bytes(ctx: &mut Context, level: u32, bytes: usize) -> Vec<u8> {
    let (data, _) = d3d9::object_data(ctx, level).unwrap_or_default();
    crate::guest::bytes(&ctx.memory, data, bytes)
        .map(<[u8]>::to_vec)
        .unwrap_or_default()
}

/// (edge, levels) of a cube texture's face 0.
fn cube_shape(tex: u32) -> (u32, usize) {
    let o = obj(tex);
    assert_eq!(o.kind, Some(d3d9::Kind::CubeTexture));
    let n = o.children.len() / 6;
    let first = o.children.first().copied().map(obj).unwrap_or_default();
    assert_eq!(first.width, first.height);
    (first.width, n)
}

/// Wine: dlls/d3dx9_36/texture.c D3DXCreateCubeTexture: D3DERR_INVALIDCALL for a NULL device or
/// out pointer; the size and levels fixed up as D3DXCheckCubeTextureRequirements does
/// (tests/texture.c test_D3DXCheckCubeTextureRequirements: D3DX_DEFAULT size is 256, 0 levels a
/// full chain, 9 levels of 64 are 7).
#[test]
fn create_cube_texture() {
    in_own_process(concat!(module_path!(), "::create_cube_texture"), || {
        let mut ctx = big_context();
        let c = &mut ctx;
        assert_eq!(
            D3DXCreateCubeTexture(c, 0, 64, 1, 0, D3DFMT_A8R8G8B8, MANAGED, OUT),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateCubeTexture(c, DEV, 64, 1, 0, D3DFMT_A8R8G8B8, MANAGED, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            D3DXCreateCubeTexture(c, DEV, D3DX_DEFAULT, 0, 0, D3DFMT_A8R8G8B8, MANAGED, OUT),
            S_OK
        );
        assert_eq!(cube_shape(out(c)), (256, 9));
        assert_eq!(
            D3DXCreateCubeTexture(c, DEV, 64, 9, 0, D3DFMT_A8R8G8B8, MANAGED, OUT),
            S_OK
        );
        assert_eq!(cube_shape(out(c)), (64, 7));
        assert_eq!(
            D3DXCreateCubeTexture(c, DEV, 0, 1, 0, D3DFMT_A8R8G8B8, MANAGED, OUT),
            S_OK
        );
        assert_eq!(cube_shape(out(c)), (256, 1));
        // test_D3DXCheckCubeTextureRequirements' 284 (20 levels asked) and 63 (9 asked) rows,
        // D3DPOOL_DEFAULT: levels by the device's CUBEMAP_POW2 and MIPCUBEMAP caps.
        let caps = 0x5000;
        assert_eq!(IDirect3DDevice9::GetDeviceCaps(c, DEV, caps), S_OK);
        let tc: u32 = c.memory.read(caps + 15 * 4);
        let (pow2, mip) = (tc & 0x2_0000 != 0, tc & 0x1_0000 != 0);
        for (size, asked, if_pow2, otherwise) in [(284, 20, 10, 9), (63, 9, 7, 6)] {
            let want = if !mip {
                1
            } else if pow2 {
                if_pow2
            } else {
                otherwise
            };
            assert_eq!(
                D3DXCreateCubeTexture(c, DEV, size, asked, 0, D3DFMT_A8R8G8B8, 0, OUT),
                S_OK,
                "{size}"
            );
            assert_eq!(cube_shape(out(c)).1, want, "{size}: levels");
        }
    });
}

/// fillfunc_volume: out = (coord.x, coord.y, coord.z, size.x).
fn install_fillfunc_volume() {
    use crate::test_util::ON_CALLBACK;
    ON_CALLBACK.with(|cb| {
        *cb.borrow_mut() = Some(Box::new(|ctx: &mut Context, _addr, a: [u32; 5]| {
            let coord: [u32; 3] = ctx.memory.read(a[1]);
            let size: [u32; 3] = ctx.memory.read(a[2]);
            assert_eq!(a[3], 0x5678);
            ctx.memory
                .write(a[0], [coord[0], coord[1], coord[2], size[0]]);
        }));
    });
}

/// test_D3DXFillVolumeTexture: every texel of every level gets fillfunc_volume's value for its
/// centre, in the level's format.
#[test]
fn fill_volume_texture() {
    in_own_process(concat!(module_path!(), "::fill_volume_texture"), || {
        use crate::test_util::CALLBACK_4;
        let mut ctx = big_context();
        let c = &mut ctx;
        assert_eq!(
            D3DXFillVolumeTexture(c, 0, CALLBACK_4, 0),
            D3DERR_INVALIDCALL
        );
        assert_eq!(
            IDirect3DDevice9::CreateVolumeTexture(
                c,
                DEV,
                4,
                4,
                4,
                0,
                0,
                D3DFMT_A8R8G8B8,
                MANAGED,
                OUT,
                0
            ),
            S_OK
        );
        let tex = out(c);
        assert_eq!(D3DXFillVolumeTexture(c, tex, 0, 0), D3DERR_INVALIDCALL);
        install_fillfunc_volume();
        assert_eq!(D3DXFillVolumeTexture(c, tex, CALLBACK_4, 0x5678), S_OK);
        let kids = obj(tex).children;
        assert_eq!(kids.len(), 3);
        let mut size = 4u32;
        for (m, &level) in kids.iter().enumerate() {
            let n = (size * size * size) as usize;
            let px: Vec<u32> = level_bytes(c, level, n * 4)
                .chunks_exact(4)
                .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect();
            assert_eq!(px.len(), n, "level {m}");
            let f = |v: f32| (v * 255.0 + 0.5) as u32;
            for z in 0..size {
                for y in 0..size {
                    for x in 0..size {
                        let s = size as f32;
                        let want = f(1.0 / s) << 24
                            | f((x as f32 + 0.5) / s) << 16
                            | f((y as f32 + 0.5) / s) << 8
                            | f((z as f32 + 0.5) / s);
                        let got = px[((z * size + y) * size + x) as usize];
                        // Wine's color_match: each channel within 1.
                        for sh in [0, 8, 16, 24] {
                            let (g, w) = ((got >> sh) & 0xff, (want >> sh) & 0xff);
                            assert!(
                                g.abs_diff(w) <= 1,
                                "level {m} ({x},{y},{z}): {got:#x}, want {want:#x}"
                            );
                        }
                    }
                }
            }
            size >>= 1;
        }

        // A1R5G5B5, one level.
        assert_eq!(
            IDirect3DDevice9::CreateVolumeTexture(
                c,
                DEV,
                4,
                4,
                4,
                1,
                0,
                D3DFMT_A1R5G5B5,
                MANAGED,
                OUT,
                0
            ),
            S_OK
        );
        let tex = out(c);
        assert_eq!(D3DXFillVolumeTexture(c, tex, CALLBACK_4, 0x5678), S_OK);
        let level = obj(tex).children[0];
        let px: Vec<u32> = level_bytes(c, level, 128)
            .chunks_exact(2)
            .map(|b| u16::from_le_bytes([b[0], b[1]]) as u32)
            .collect();
        let f = |v: f32| (v * 31.0 + 0.5) as u32;
        for z in 0..4u32 {
            for y in 0..4u32 {
                for x in 0..4u32 {
                    let e = [
                        1,
                        f((x as f32 + 0.5) / 4.0),
                        f((y as f32 + 0.5) / 4.0),
                        f((z as f32 + 0.5) / 4.0),
                    ];
                    let v = px[((z * 4 + y) * 4 + x) as usize];
                    let g = [v >> 15, v >> 10 & 0x1f, v >> 5 & 0x1f, v & 0x1f];
                    for (gi, ei) in g.iter().zip(e) {
                        assert!(gi.abs_diff(ei) <= 1, "({x},{y},{z}): {v:#x}");
                    }
                }
            }
        }

        // tests/texture.c:1869-1873: a D3DPOOL_DEFAULT volume texture won't lock:
        // D3DERR_INVALIDCALL.
        assert_eq!(
            IDirect3DDevice9::CreateVolumeTexture(
                c,
                DEV,
                4,
                4,
                4,
                0,
                0,
                D3DFMT_A8R8G8B8,
                0,
                OUT,
                0
            ),
            S_OK
        );
        assert_eq!(
            D3DXFillVolumeTexture(c, out(c), CALLBACK_4, 0x5678),
            D3DERR_INVALIDCALL
        );

        // A compressed format: D3DERR_INVALIDCALL (Wine's "Unsupported texture format").
        assert_eq!(
            IDirect3DDevice9::CreateVolumeTexture(c, DEV, 4, 4, 4, 1, 0, DXT1, MANAGED, OUT, 0),
            S_OK
        );
        assert_eq!(
            D3DXFillVolumeTexture(c, out(c), CALLBACK_4, 0x5678),
            D3DERR_INVALIDCALL
        );
    });
}

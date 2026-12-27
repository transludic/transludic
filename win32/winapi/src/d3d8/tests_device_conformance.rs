//! Unit tests for D3D8 device conformance fixes: CheckDeviceType UNKNOWN backbuffer refusal,
//! ValidateVertexShader decl/const checks, GetContainer E_NOINTERFACE, LockRect invalid rect
//! validation and output zeroing on cube/scratch surfaces, CreateImageSurface YUY2 core format
//! acceptance, Format == UNKNOWN preserving *ppOut, and Present on a destroyed window.

use super::edge_tests::{device, setup};
use super::translate::caps;
use super::*;
use crate::test_util::in_own_process;

const A: u32 = 0x2000;
const OUT: u32 = 0x5000;
const D3DFMT_A8R8G8B8: u32 = 21;
const D3DFMT_R5G6B5: u32 = 23;
const D3DFMT_YUY2: u32 = u32::from_le_bytes(*b"YUY2");

#[test]
fn check_device_type_rejects_unknown_backbuffer() {
    in_own_process(
        concat!(
            module_path!(),
            "::check_device_type_rejects_unknown_backbuffer"
        ),
        || {
            let mut ctx = setup();
            let d3d = Direct3DCreate8(&mut ctx, 220);
            assert_eq!(
                IDirect3D8::CheckDeviceType(&mut ctx, d3d, 0, 1, D3DFMT_R5G6B5, 0, 1),
                d3d9::D3DERR_NOTAVAILABLE
            );
            assert_eq!(
                IDirect3D8::CheckDeviceType(&mut ctx, d3d, 0, 1, D3DFMT_R5G6B5, D3DFMT_R5G6B5, 1),
                S_OK
            );
        },
    );
}

#[test]
fn validate_vertex_shader_checks_decl_and_const_count() {
    in_own_process(
        concat!(
            module_path!(),
            "::validate_vertex_shader_checks_decl_and_const_count"
        ),
        || {
            let mut ctx = setup();
            // vs_1_1; dp4 oPos.x, v0, c3; end
            let vs = [
                0xfffe_0101u32,
                0x0000_0009,
                0xc001_0000,
                0x90e4_0000,
                0xa0e4_0003,
                0x0000_ffff,
            ];
            for (i, &w) in vs.iter().enumerate() {
                ctx.memory.write::<u32>(A + (i as u32) * 4, w);
            }
            // Declaration with D3DVSDE_NORMAL (reg 3) instead of D3DVSDE_POSITION (reg 0).
            let decl_bad = [0x2000_0000u32, 0x4002_0003, 0xffff_ffff];
            let decl_addr = A + 0x40;
            for (i, &w) in decl_bad.iter().enumerate() {
                ctx.memory.write::<u32>(decl_addr + (i as u32) * 4, w);
            }
            assert_eq!(
                ValidateVertexShader(&mut ctx, A, decl_addr, 0, 0, 0),
                E_FAIL
            );

            let caps_addr = A + 0x100;
            ctx.memory.write::<u32>(
                caps_addr + 4 * caps::VERTEX_SHADER_VERSION as u32,
                0xfffe_0101,
            );
            ctx.memory
                .write::<u32>(caps_addr + 4 * caps::MAX_VERTEX_SHADER_CONST as u32, 3);
            assert_eq!(
                ValidateVertexShader(&mut ctx, A, 0, caps_addr, 0, 0),
                E_FAIL
            );
            ctx.memory
                .write::<u32>(caps_addr + 4 * caps::MAX_VERTEX_SHADER_CONST as u32, 4);
            assert_eq!(ValidateVertexShader(&mut ctx, A, 0, caps_addr, 0, 0), S_OK);
        },
    );
}

#[test]
fn get_container_rejects_surface_and_volume_iids() {
    in_own_process(
        concat!(
            module_path!(),
            "::get_container_rejects_surface_and_volume_iids"
        ),
        || {
            let mut ctx = setup();
            let (_, dev) = device(&mut ctx);
            assert_eq!(
                IDirect3DDevice8::CreateTexture(
                    &mut ctx,
                    dev,
                    16,
                    16,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_MANAGED,
                    OUT,
                ),
                S_OK
            );
            let tex = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DTexture8::GetSurfaceLevel(&mut ctx, tex, 0, OUT + 4),
                S_OK
            );
            let surf = ctx.memory.read::<u32>(OUT + 4);
            // IID_IDirect3DSurface8 = {B96EEBCA-B326-4EA5-882F-2FF5BAE021DD}
            let iid_surf: [u8; 16] = [
                0xCA, 0xEB, 0x6E, 0xB9, 0x26, 0xB3, 0xA5, 0x4E, 0x88, 0x2F, 0x2F, 0xF5, 0xBA, 0xE0,
                0x21, 0xDD,
            ];
            for (i, &b) in iid_surf.iter().enumerate() {
                ctx.memory.write::<u8>(A + i as u32, b);
            }
            ctx.memory.write::<u32>(OUT + 8, 0xdead_beef);
            assert_eq!(
                IDirect3DSurface8::GetContainer(&mut ctx, surf, A, OUT + 8),
                0x8000_4002
            );
            assert_eq!(ctx.memory.read::<u32>(OUT + 8), 0);
        },
    );
}

#[test]
fn cube_lock_rect_validates_and_zeroes_on_error() {
    in_own_process(
        concat!(
            module_path!(),
            "::cube_lock_rect_validates_and_zeroes_on_error"
        ),
        || {
            let mut ctx = setup();
            let (_, dev) = device(&mut ctx);
            assert_eq!(
                IDirect3DDevice8::CreateCubeTexture(
                    &mut ctx,
                    dev,
                    16,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_MANAGED,
                    OUT,
                ),
                S_OK
            );
            let cube = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirect3DCubeTexture8::GetCubeMapSurface(&mut ctx, cube, 1, 0, OUT + 4),
                S_OK
            );
            let face = ctx.memory.read::<u32>(OUT + 4);
            // Empty rect (4,4)-(4,8) must fail and zero locked_rect.
            ctx.memory.write::<[i32; 4]>(A, [4, 4, 4, 8]);
            ctx.memory.write::<[u32; 2]>(OUT + 16, [1, 0xdead_beef]);
            assert_eq!(
                IDirect3DSurface8::LockRect(&mut ctx, face, OUT + 16, A, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<[u32; 2]>(OUT + 16), [0, 0]);
            // Double lock via IDirect3DCubeTexture8 must fail and zero locked_rect.
            assert_eq!(
                IDirect3DCubeTexture8::LockRect(&mut ctx, cube, 1, 0, OUT + 16, 0, 0),
                S_OK
            );
            ctx.memory.write::<[u32; 2]>(OUT + 24, [1, 0xdead_beef]);
            assert_eq!(
                IDirect3DCubeTexture8::LockRect(&mut ctx, cube, 1, 0, OUT + 24, 0, 0),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<[u32; 2]>(OUT + 24), [0, 0]);
            // UnlockRect twice on cube texture in D3D8 returns D3DERR_INVALIDCALL the second time.
            assert_eq!(
                IDirect3DCubeTexture8::UnlockRect(&mut ctx, cube, 1, 0),
                S_OK
            );
            assert_eq!(
                IDirect3DCubeTexture8::UnlockRect(&mut ctx, cube, 1, 0),
                D3DERR_INVALIDCALL
            );
        },
    );
}

#[test]
fn image_surface_accepts_yuy2_and_unknown_format_preserves_out() {
    in_own_process(
        concat!(
            module_path!(),
            "::image_surface_accepts_yuy2_and_unknown_format_preserves_out"
        ),
        || {
            let mut ctx = setup();
            let (_, dev) = device(&mut ctx);
            assert_eq!(
                IDirect3DDevice8::CreateImageSurface(&mut ctx, dev, 1, 1, D3DFMT_YUY2, OUT),
                S_OK
            );
            // Unknown format preserves *ppOut for CreateTexture/CreateRenderTarget, zeroes for CreateImageSurface.
            ctx.memory.write::<u32>(OUT + 4, 0xdead_beef);
            assert_eq!(
                IDirect3DDevice8::CreateTexture(&mut ctx, dev, 16, 16, 1, 0, 0, 0, OUT + 4),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0xdead_beef);
            assert_eq!(
                IDirect3DDevice8::CreateRenderTarget(&mut ctx, dev, 16, 16, 0, 0, 0, OUT + 4),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0xdead_beef);
            assert_eq!(
                IDirect3DDevice8::CreateImageSurface(&mut ctx, dev, 16, 16, 0, OUT + 4),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0);
            // Depth-stencil formats are rejected both by CheckDeviceFormat(SURFACE, 0) and
            // CreateImageSurface (consistent with d3d8/tests/device.c test_resource_format).
            assert_eq!(
                IDirect3D8::CheckDeviceFormat(
                    &mut ctx,
                    0,
                    0,
                    1,
                    D3DFMT_X8R8G8B8,
                    0,
                    1,
                    75, // D3DFMT_D24S8
                ),
                crate::d3d9::D3DERR_NOTAVAILABLE
            );
            assert_eq!(
                IDirect3DDevice8::CreateImageSurface(&mut ctx, dev, 16, 16, 75, OUT + 4),
                D3DERR_INVALIDCALL
            );
            assert_eq!(ctx.memory.read::<u32>(OUT + 4), 0);
        },
    );
}

//! IDirect3DDevice3 on crate::ddraw surfaces (IDirect3D3::CreateDevice): the version-specific
//! behaviour Wine's d3d_device3_* keep on the device object the older interfaces share, and
//! FVF, strided and texture-stage draws read back from the RGB565 target.
// provenance: clean (expected values from the DirectX 6 SDK's IDirect3DDevice3 documentation and
// Wine's ddraw4.c checks of the same calls)

use super::*;

const RED: u16 = 0xf800;
const GREEN: u16 = 0x07e0;
const BLUE: u16 = 0x001f;
const VERTS: u32 = 0x3000;
const POS: u32 = 0x3400;
const COL: u32 = 0x3600;
const IDX: u32 = 0x3800;
const STRIDED: u32 = 0x3900; // D3DDRAWPRIMITIVESTRIDEDDATA, 96 bytes
const E_NOINTERFACE: u32 = 0x8000_4002;
const DDERR_INVALIDPIXELFORMAT: u32 = 0x8876_0091;
const DDERR_INVALIDCAPS: u32 = 0x8876_0064;

/// D3DFVF_XYZRHW | D3DFVF_DIFFUSE.
const FVF_RHW_DIFFUSE: u32 = 0x44;
/// D3DFVF_TLVERTEX.
const FVF_TLVERTEX: u32 = 0x1c4;

struct Dev3 {
    d3d3: u32,
    dev: u32,
    rt: u32,
    vp: u32,
}

/// A HAL IDirect3DDevice3 on a 64x64 RGB565 video-memory target, a full-target viewport
/// current, Z and fog off.
fn device3(ctx: &mut Context, dd: u32) -> Dev3 {
    let iid = set_iid(ctx, "IID_IDirect3D3");
    assert_eq!(IDirectDraw::QueryInterface(ctx, dd, iid, OUT) as u32, 0);
    let d3d3 = r32(ctx, OUT);
    let rt = make_surface(ctx, dd, OFFSCREENPLAIN | DEVICE3D | VIDEOMEMORY, 64, 64, 0);
    let hal = set_iid(ctx, "IID_IDirect3DHALDevice");
    assert_eq!(IDirect3D3::CreateDevice(ctx, d3d3, hal, rt, OUT, 0), 0);
    let dev = r32(ctx, OUT);
    assert_ne!(dev, 0);
    IDirect3D3::CreateViewport(ctx, d3d3, OUT, 0);
    let vp = r32(ctx, OUT);
    assert_eq!(IDirect3DDevice3::AddViewport(ctx, dev, vp), 0);
    fill(ctx, V, 44, 0);
    w32(ctx, V, 44);
    w32(ctx, V + 12, 64);
    w32(ctx, V + 16, 64);
    for (i, x) in [32.0f32, 32.0, 1.0, 1.0, 0.0, 1.0].iter().enumerate() {
        wf(ctx, V + 20 + 4 * i as u32, *x);
    }
    IDirect3DViewport3::SetViewport(ctx, vp, V);
    assert_eq!(IDirect3DDevice3::SetCurrentViewport(ctx, dev, vp), 0);
    IDirect3DDevice3::SetRenderState(ctx, dev, 7, 0); // ZENABLE
    IDirect3DDevice3::SetRenderState(ctx, dev, 28, 0); // FOGENABLE
    Dev3 { d3d3, dev, rt, vp }
}

fn new_dd(ctx: &mut Context) -> u32 {
    DirectDrawCreate(ctx, 0, OUT, 0);
    let dd = r32(ctx, OUT);
    IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8);
    dd
}

/// The target's pixels at (8, 40) (the quad's lower-left half) and (40, 8) (upper-right).
fn pixels(ctx: &mut Context, rt: u32) -> [u16; 2] {
    fill(ctx, DESC, 108, 0);
    w32(ctx, DESC, 108);
    assert_eq!(IDirectDrawSurface::Lock(ctx, rt, 0, DESC, 1, 0) as u32, 0);
    let (pitch, bits) = (r32(ctx, DESC + 16), r32(ctx, DESC + 36));
    let p = |ctx: &Context, x: u32, y: u32| ctx.memory.read::<u16>(bits + y * pitch + 2 * x);
    let out = [p(ctx, 8, 40), p(ctx, 40, 8)];
    IDirectDrawSurface::Unlock(ctx, rt, 0);
    out
}

/// The 64x64 quad's corners as a triangle list (two triangles, six vertices).
const QUAD: [(f32, f32); 6] = [
    (0.0, 0.0),
    (64.0, 0.0),
    (0.0, 64.0),
    (0.0, 64.0),
    (64.0, 0.0),
    (64.0, 64.0),
];

#[test]
fn qi_answers_device3_only_on_version_3() {
    in_own_process(
        concat!(module_path!(), "::qi_answers_device3_only_on_version_3"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let d = device3(ctx, dd);
            let iid = set_iid(ctx, "IID_IDirect3DDevice3");
            assert_eq!(IDirect3DDevice3::QueryInterface(ctx, d.dev, iid, OUT), 0);
            assert_eq!(r32(ctx, OUT), d.dev);
            IDirect3DDevice3::Release(ctx, d.dev);
            for name in ["IID_IDirect3DDevice2", "IID_IDirect3DDevice"] {
                let iid = set_iid(ctx, name);
                w32(ctx, OUT, 0);
                assert_eq!(IDirect3DDevice3::QueryInterface(ctx, d.dev, iid, OUT), 0);
                let p = r32(ctx, OUT);
                assert!(p != 0 && p != d.dev, "{name}");
                IDirect3DDevice2::Release(ctx, p);
            }
            // A version 2 device has no IDirect3DDevice3 (Wine: device->version == 3 only).
            let (dev2, _, _) = bridge_device(ctx, dd, None);
            let iid = set_iid(ctx, "IID_IDirect3DDevice3");
            w32(ctx, OUT, 0xdead);
            assert_eq!(
                IDirect3DDevice2::QueryInterface(ctx, dev2, iid, OUT),
                E_NOINTERFACE
            );
            assert_eq!(r32(ctx, OUT), 0);
            // GetDirect3D answers the DirectDraw object's IDirect3D3; GetRenderTarget the
            // target's IDirectDrawSurface4 (not version 2's IDirectDrawSurface).
            assert_eq!(IDirect3DDevice3::GetDirect3D(ctx, d.dev, OUT), 0);
            assert_eq!(r32(ctx, OUT), d.d3d3);
            IDirect3D3::Release(ctx, d.d3d3);
            assert_eq!(IDirect3DDevice3::GetRenderTarget(ctx, d.dev, OUT), 0);
            let rt4 = r32(ctx, OUT);
            let iid = set_iid(ctx, "IID_IDirectDrawSurface4");
            assert_eq!(
                IDirectDrawSurface::QueryInterface(ctx, d.rt, iid, OUT2) as u32,
                0
            );
            assert_eq!(rt4, r32(ctx, OUT2));
            assert_ne!(rt4, d.rt);
        },
    );
}

#[test]
fn d3d3_refusals() {
    in_own_process(concat!(module_path!(), "::d3d3_refusals"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let dd = new_dd(ctx);
        let d = device3(ctx, dd);
        let hal = set_iid(ctx, "IID_IDirect3DHALDevice");
        assert_eq!(
            IDirect3D3::EnumZBufferFormats(ctx, d.d3d3, hal, 0, 0),
            DDERR_INVALIDPARAMS
        );
        assert_eq!(
            IDirect3D3::CreateDevice(ctx, d.d3d3, hal, d.rt, OUT, d.d3d3),
            CLASS_E_NOAGGREGATION
        );
        // Not a 3D device surface: DDERR_INVALIDCAPS, the out pointer NULL.
        let plain = make_surface(ctx, dd, OFFSCREENPLAIN | VIDEOMEMORY, 64, 64, 0);
        w32(ctx, OUT, 0xdead);
        assert_eq!(
            IDirect3D3::CreateDevice(ctx, d.d3d3, hal, plain, OUT, 0),
            DDERR_INVALIDCAPS
        );
        assert_eq!(r32(ctx, OUT), 0);
    });
}

/// A depth buffer given as the render target: DDERR_INVALIDPIXELFORMAT from both versions, but
/// version 3 keeps it with a reference added (d3d_device3_SetRenderTarget), version 2 without.
#[test]
fn depth_render_target_reference_by_version() {
    in_own_process(
        concat!(module_path!(), "::depth_render_target_reference_by_version"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let d = device3(ctx, dd);
            let z = make_surface(ctx, dd, ZBUFFER | DEVICE3D | VIDEOMEMORY, 64, 64, 16);
            let before = surf_ref(ctx, z);
            assert_eq!(
                IDirect3DDevice3::SetRenderTarget(ctx, d.dev, z, 0),
                DDERR_INVALIDPIXELFORMAT
            );
            assert_eq!(surf_ref(ctx, z), before + 1);
            let (dev2, _, _) = bridge_device(ctx, dd, None);
            let z2 = make_surface(ctx, dd, ZBUFFER | DEVICE3D | VIDEOMEMORY, 64, 64, 16);
            let before = surf_ref(ctx, z2);
            assert_eq!(
                IDirect3DDevice2::SetRenderTarget(ctx, dev2, z2, 0),
                DDERR_INVALIDPIXELFORMAT
            );
            assert_eq!(surf_ref(ctx, z2), before);
        },
    );
}

/// TEXTUREMAPBLEND sets up stage 0 and turns on legacy blending (the MODULATE alpha fixup);
/// a texture stage state set to a new value ends it, the same value doesn't, and
/// TEXTUREMAPBLEND reads back as set either way.
#[test]
fn texture_stage_state_ends_legacy_blending() {
    in_own_process(
        concat!(module_path!(), "::texture_stage_state_ends_legacy_blending"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let d = device3(ctx, dd);
            let map_blend = || crate::d3d6::lock().map_blend;
            assert_eq!(map_blend(), Some(2)); // D3DTBLEND_MODULATE at creation
            // D3DTSS_COLOROP (1): the value it has changes nothing.
            assert_eq!(
                IDirect3DDevice3::GetTextureStageState(ctx, d.dev, 0, 1, OUT),
                0
            );
            let op = r32(ctx, OUT);
            assert_eq!(
                IDirect3DDevice3::SetTextureStageState(ctx, d.dev, 0, 1, op),
                0
            );
            assert_eq!(map_blend(), Some(2));
            assert_eq!(
                IDirect3DDevice3::SetTextureStageState(ctx, d.dev, 0, 1, 2),
                0
            );
            assert_eq!(map_blend(), None);
            assert_eq!(
                IDirect3DDevice3::GetTextureStageState(ctx, d.dev, 0, 1, OUT),
                0
            );
            assert_eq!(r32(ctx, OUT), 2);
            assert_eq!(IDirect3DDevice3::GetRenderState(ctx, d.dev, 21, OUT), 0);
            assert_eq!(r32(ctx, OUT), 2);
            // The same TEXTUREMAPBLEND again does nothing; a new one is legacy again.
            IDirect3DDevice3::SetRenderState(ctx, d.dev, 21, 2);
            assert_eq!(map_blend(), None);
            IDirect3DDevice3::SetRenderState(ctx, d.dev, 21, 4);
            assert_eq!(map_blend(), Some(4));
            // Out of range: a state past TEXTURETRANSFORMFLAGS or stage 8+ is D3D_OK, ignored;
            // a NULL out is DDERR_INVALIDPARAMS; stage 8's state reads 0.
            assert_eq!(
                IDirect3DDevice3::SetTextureStageState(ctx, d.dev, 0, 25, 7),
                0
            );
            assert_eq!(
                IDirect3DDevice3::SetTextureStageState(ctx, d.dev, 8, 1, 7),
                0
            );
            assert_eq!(
                IDirect3DDevice3::GetTextureStageState(ctx, d.dev, 0, 1, 0),
                DDERR_INVALIDPARAMS
            );
            w32(ctx, OUT, 0xdead);
            assert_eq!(
                IDirect3DDevice3::GetTextureStageState(ctx, d.dev, 8, 1, OUT),
                0
            );
            assert_eq!(r32(ctx, OUT), 0);
        },
    );
}

/// SetTexture/GetTexture by IDirect3DTexture2; on a HAL device a surface without
/// DDSCAPS_TEXTURE binds nothing (GetTexture NULL); the texture handle render state follows
/// stage 0.
#[test]
fn set_and_get_texture() {
    in_own_process(concat!(module_path!(), "::set_and_get_texture"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let dd = new_dd(ctx);
        let d = device3(ctx, dd);
        let tex = make_surface(ctx, dd, TEXTURE | VIDEOMEMORY, 8, 8, 0);
        let iid = set_iid(ctx, "IID_IDirect3DTexture2");
        assert_eq!(
            IDirectDrawSurface::QueryInterface(ctx, tex, iid, OUT) as u32,
            0
        );
        let t2 = r32(ctx, OUT);
        assert_eq!(IDirect3DDevice3::SetTexture(ctx, d.dev, 0, t2), 0);
        let before = surf_ref(ctx, tex);
        assert_eq!(IDirect3DDevice3::GetTexture(ctx, d.dev, 0, OUT), 0);
        assert_eq!(r32(ctx, OUT), t2);
        // Wine: the reference goes on IDirectDrawSurface7 (d3d_device7_GetTexture), not on
        // the IDirectDrawSurface the texture was made through.
        assert_eq!(surf_ref(ctx, tex), before);
        assert_eq!(IDirect3DDevice3::GetRenderState(ctx, d.dev, 1, OUT), 0);
        // No GetHandle was called: the texture has no handle (Wine: root->Handle 0).
        assert_eq!(r32(ctx, OUT), 0);
        assert_eq!(
            IDirect3DDevice3::GetTexture(ctx, d.dev, 0, 0),
            DDERR_INVALIDPARAMS
        );
        w32(ctx, OUT, 0xdead);
        assert_eq!(IDirect3DDevice3::GetTexture(ctx, d.dev, 9, OUT), 0);
        assert_eq!(r32(ctx, OUT), 0);
        let plain = make_surface(ctx, dd, OFFSCREENPLAIN | VIDEOMEMORY, 8, 8, 0);
        let iid = set_iid(ctx, "IID_IDirect3DTexture2");
        assert_eq!(
            IDirectDrawSurface::QueryInterface(ctx, plain, iid, OUT) as u32,
            0
        );
        let p2 = r32(ctx, OUT);
        assert_eq!(IDirect3DDevice3::SetTexture(ctx, d.dev, 1, p2), 0);
        w32(ctx, OUT, 0xdead);
        assert_eq!(IDirect3DDevice3::GetTexture(ctx, d.dev, 1, OUT), 0);
        // Windows answers the surface made without DDSCAPS_TEXTURE on a HAL device too
        // (ddraw4.c test_texture_wrong_caps:19161; Wine todo_wine answers NULL).
        assert_eq!(r32(ctx, OUT), p2);
        assert_eq!(IDirect3DDevice3::SetTexture(ctx, d.dev, 0, 0), 0);
        w32(ctx, OUT, 0xdead);
        assert_eq!(IDirect3DDevice3::GetTexture(ctx, d.dev, 0, OUT), 0);
        assert_eq!(r32(ctx, OUT), 0);
    });
}

/// Wine's pack_strided_data: per vertex, the FVF's parts in order from their own arrays and
/// strides (XYZRHW four floats, diffuse a dword, a three-float texture set by
/// D3DFVF_TEXCOORDSIZE3(0)); pointers the FVF doesn't name aren't read.
#[test]
fn strided_vertices_pack_in_fvf_order() {
    in_own_process(
        concat!(module_path!(), "::strided_vertices_pack_in_fvf_order"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            fill(ctx, STRIDED, 96, 0xee); // unnamed pointers: garbage
            for i in 0..2u32 {
                for k in 0..4 {
                    w32(ctx, POS + 20 * i + 4 * k, 0x100 * (i + 1) + k);
                }
                w32(ctx, COL + 12 * i, 0xc0 + i);
                for k in 0..3 {
                    w32(ctx, VERTS + 16 * i + 4 * k, 0x200 * (i + 1) + k);
                }
            }
            w32(ctx, STRIDED, POS);
            w32(ctx, STRIDED + 4, 20);
            w32(ctx, STRIDED + 16, COL);
            w32(ctx, STRIDED + 20, 12);
            w32(ctx, STRIDED + 32, VERTS);
            w32(ctx, STRIDED + 36, 16);
            let fvf = 0x4 | 0x40 | 0x100 | (1 << 16);
            let got = super::super::device::pack_strided(ctx, STRIDED, fvf, 2).unwrap();
            let words: Vec<u32> = got
                .chunks_exact(4)
                .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
                .collect();
            assert_eq!(
                words,
                [
                    0x100, 0x101, 0x102, 0x103, 0xc0, 0x200, 0x201, 0x202, //
                    0x200, 0x201, 0x202, 0x203, 0xc1, 0x400, 0x401, 0x402,
                ]
            );
            // XYZ (not RHW) takes three floats; no FVF parts, nothing.
            let xyz = super::super::device::pack_strided(ctx, STRIDED, 0x2, 1).unwrap();
            assert_eq!(xyz.len(), 12);
            assert_eq!(
                super::super::device::pack_strided(ctx, STRIDED, 0, 3)
                    .unwrap()
                    .len(),
                0
            );
        },
    );
}

/// Drawn and read back: DrawPrimitive with an FVF (D3DTLVERTEX), DrawPrimitiveStrided from
/// separate position and colour arrays, and DrawIndexedPrimitiveStrided; zero vertices or
/// indices draw nothing and answer D3D_OK.
#[test]
fn fvf_and_strided_draws_fill_the_target() {
    in_own_process(
        concat!(module_path!(), "::fvf_and_strided_draws_fill_the_target"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let d = device3(ctx, dd);
            // D3DTLVERTEX list, blue.
            clear_rt(ctx, d.vp);
            for (i, &(x, y)) in QUAD.iter().enumerate() {
                let at = VERTS + 32 * i as u32;
                put_verts(
                    ctx,
                    at,
                    &[[f(x), f(y), f(0.5), f(1.0), 0xff00_00ff, 0, 0, 0]],
                );
            }
            IDirect3DDevice3::BeginScene(ctx, d.dev);
            assert_eq!(
                IDirect3DDevice3::DrawPrimitive(ctx, d.dev, 4, FVF_TLVERTEX, VERTS, 6, 0),
                0
            );
            IDirect3DDevice3::EndScene(ctx, d.dev);
            assert_eq!(pixels(ctx, d.rt), [BLUE, BLUE]);
            // Strided: positions (XYZRHW, stride 16) and colours (stride 4) apart, red.
            clear_rt(ctx, d.vp);
            fill(ctx, STRIDED, 96, 0);
            for (i, &(x, y)) in QUAD.iter().enumerate() {
                let i = i as u32;
                for (k, v) in [x, y, 0.5, 1.0].iter().enumerate() {
                    wf(ctx, POS + 16 * i + 4 * k as u32, *v);
                }
                w32(ctx, COL + 4 * i, 0xffff_0000);
            }
            w32(ctx, STRIDED, POS);
            w32(ctx, STRIDED + 4, 16);
            w32(ctx, STRIDED + 16, COL);
            w32(ctx, STRIDED + 20, 4);
            IDirect3DDevice3::BeginScene(ctx, d.dev);
            assert_eq!(
                IDirect3DDevice3::DrawPrimitiveStrided(
                    ctx,
                    d.dev,
                    4,
                    FVF_RHW_DIFFUSE,
                    STRIDED,
                    6,
                    0
                ),
                0
            );
            IDirect3DDevice3::EndScene(ctx, d.dev);
            assert_eq!(pixels(ctx, d.rt), [RED, RED]);
            // Indexed strided: the first four corners as a strip by index, green.
            clear_rt(ctx, d.vp);
            let corners = [(0.0f32, 0.0f32), (64.0, 0.0), (0.0, 64.0), (64.0, 64.0)];
            for (i, &(x, y)) in corners.iter().enumerate() {
                let i = i as u32;
                for (k, v) in [x, y, 0.5, 1.0].iter().enumerate() {
                    wf(ctx, POS + 16 * i + 4 * k as u32, *v);
                }
                w32(ctx, COL + 4 * i, 0xff00_ff00);
            }
            for (i, v) in [0u16, 1, 2, 3].iter().enumerate() {
                ctx.memory.write::<u16>(IDX + 2 * i as u32, *v);
            }
            IDirect3DDevice3::BeginScene(ctx, d.dev);
            assert_eq!(
                IDirect3DDevice3::DrawIndexedPrimitiveStrided(
                    ctx,
                    d.dev,
                    5,
                    FVF_RHW_DIFFUSE,
                    STRIDED,
                    4,
                    IDX,
                    4,
                    0
                ),
                0
            );
            // Nothing to draw: D3D_OK, the target as it was.
            assert_eq!(
                IDirect3DDevice3::DrawIndexedPrimitiveStrided(
                    ctx,
                    d.dev,
                    5,
                    FVF_RHW_DIFFUSE,
                    STRIDED,
                    4,
                    IDX,
                    0,
                    0
                ),
                0
            );
            assert_eq!(
                IDirect3DDevice3::DrawPrimitiveStrided(ctx, d.dev, 4, FVF_RHW_DIFFUSE, 0, 0, 0),
                0
            );
            IDirect3DDevice3::EndScene(ctx, d.dev);
            assert_eq!(pixels(ctx, d.rt), [GREEN, GREEN]);
            assert_eq!(IDirect3DDevice3::Release(ctx, d.dev), 0);
        },
    );
}

/// Two DirectDraw objects (ddraw4.c test_cross_device_blt): each has its own IDirect3D3, and a
/// device's GetDirect3D answers its own object's, whose QueryInterface reaches that DirectDraw,
/// not the newer one.
#[test]
fn each_directdraw_has_its_own_direct3d() {
    in_own_process(
        concat!(module_path!(), "::each_directdraw_has_its_own_direct3d"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd_a = new_dd(ctx);
            let a = device3(ctx, dd_a);
            let dd_b = new_dd(ctx);
            assert_ne!(dd_a, dd_b);
            let b = device3(ctx, dd_b);
            assert_ne!(a.d3d3, b.d3d3);
            for (d, dd) in [(&a, dd_a), (&b, dd_b)] {
                assert_eq!(IDirect3DDevice3::GetDirect3D(ctx, d.dev, OUT), 0);
                let d3d = r32(ctx, OUT);
                assert_eq!(d3d, d.d3d3);
                let iid = set_iid(ctx, "IID_IDirectDraw");
                assert_eq!(IDirect3D3::QueryInterface(ctx, d3d, iid, OUT), 0);
                assert_eq!(r32(ctx, OUT), dd);
                IDirectDraw::Release(ctx, dd);
                IDirect3D3::Release(ctx, d3d);
            }
        },
    );
}

/// A garbage vertex count with a stride-0 array (which never fails its read) is refused with
/// DDERR_OUTOFMEMORY before any host allocation, as Wine's streaming-buffer map fails; a vertex
/// is packed as Wine's pack_strided_data does (XYZB1's position by the XYZRHW bit test).
#[test]
fn strided_garbage_count_is_refused_and_vertices_padded() {
    in_own_process(
        concat!(
            module_path!(),
            "::strided_garbage_count_is_refused_and_vertices_padded"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            fill(ctx, STRIDED, 96, 0);
            w32(ctx, STRIDED, POS); // position, stride 0
            w32(ctx, STRIDED + 16, COL); // diffuse, stride 0
            assert_eq!(
                super::super::device::pack_strided(ctx, STRIDED, FVF_RHW_DIFFUSE, 0x4000_0000),
                Err(0x8007_000e)
            );
            let dd = new_dd(ctx);
            let d = device3(ctx, dd);
            assert_eq!(
                IDirect3DDevice3::DrawPrimitiveStrided(
                    ctx,
                    d.dev,
                    4,
                    FVF_RHW_DIFFUSE,
                    STRIDED,
                    0x4000_0000,
                    0
                ),
                0x8007_000e
            );
            // D3DFVF_XYZB1 | DIFFUSE (0x46): Wine's pack_strided_data tests the XYZRHW bit
            // (0x4), which XYZB1 (0x6) has, so it copies 16 position bytes, then the colour.
            fill(ctx, POS, 16, 0x11);
            w32(ctx, COL, 0xc0c0_c0c0);
            let v = super::super::device::pack_strided(ctx, STRIDED, 0x6 | 0x40, 1).unwrap();
            assert_eq!(v.len(), 20);
            assert_eq!(&v[..16], &[0x11; 16]);
            assert_eq!(&v[16..], &[0xc0; 4]);
        },
    );
}

/// Issue 1852: a garbage strided count under the 64 MB pack cap but past what the heap holds
/// (10 MB of vertices against a 4 MB heap) is DDERR_OUTOFMEMORY, not a host panic in the
/// guest-heap allocation; a garbage index count is refused before any index is copied.
#[test]
fn strided_draw_past_the_heap_is_out_of_memory() {
    in_own_process(
        concat!(
            module_path!(),
            "::strided_draw_past_the_heap_is_out_of_memory"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            fill(ctx, STRIDED, 96, 0);
            w32(ctx, STRIDED, POS); // position, stride 0
            w32(ctx, STRIDED + 16, COL); // diffuse, stride 0
            let dd = new_dd(ctx);
            let d = device3(ctx, dd);
            assert_eq!(
                IDirect3DDevice3::DrawPrimitiveStrided(
                    ctx,
                    d.dev,
                    4,
                    FVF_RHW_DIFFUSE,
                    STRIDED,
                    0x8_0000,
                    0
                ),
                0x8007_000e
            );
            assert_eq!(
                IDirect3DDevice3::DrawIndexedPrimitiveStrided(
                    ctx,
                    d.dev,
                    4,
                    FVF_RHW_DIFFUSE,
                    STRIDED,
                    3,
                    IDX,
                    0x4000_0000,
                    0
                ),
                0x8007_000e
            );
            assert_eq!(
                IDirect3DDevice3::DrawPrimitiveStrided(
                    ctx,
                    d.dev,
                    4,
                    FVF_RHW_DIFFUSE,
                    STRIDED,
                    0x4000_0000,
                    0
                ),
                0x8007_000e
            );
            // Both 64 MB caps are ours, not Wine's: logged as differences.
            let faked = crate::faked::snapshot();
            for what in [
                "Draw(Indexed)PrimitiveStrided past 64 MB",
                "DrawIndexedPrimitiveStrided past 64 MB",
            ] {
                assert!(
                    faked.iter().any(|(kind, area, w, _)| *kind == "differs"
                        && *area == "d3dim"
                        && w.starts_with(what)),
                    "{what}"
                );
            }
            // The device still draws afterwards (nothing was left allocated or locked).
            fill(ctx, IDX, 6, 0);
            assert_eq!(
                IDirect3DDevice3::DrawIndexedPrimitiveStrided(
                    ctx,
                    d.dev,
                    4,
                    FVF_RHW_DIFFUSE,
                    STRIDED,
                    3,
                    IDX,
                    3,
                    0
                ),
                0
            );
        },
    );
}

/// A buffer past the 64 MB cap or wrapping, of 65535+ vertices: D3DERR_TOOMANYVERTICES, the
/// out pointer left alone as Wine's d3d3_CreateVertexBuffer on failure (issue 1852; the Windows drivers' 16-bit-index limit that Wine's ddraw4.c
/// test_draw_timing accepts before retrying with 65534).
#[test]
fn vertex_buffer_past_the_cap_is_too_many_vertices() {
    in_own_process(
        concat!(
            module_path!(),
            "::vertex_buffer_past_the_cap_is_too_many_vertices"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let d = device3(ctx, dd);
            // XYZ (12 bytes) x 0x0100_0000 = 192 MB, no wrap.
            ctx.memory.write::<[u32; 4]>(BUF, [16, 0, 0x2, 0x0100_0000]);
            w32(ctx, OUT, 0xdead);
            assert_eq!(
                IDirect3D3::CreateVertexBuffer(ctx, d.d3d3, BUF, OUT, 0, 0),
                0x8876_0825
            );
            assert_eq!(r32(ctx, OUT), 0xdead);
            // A size that wraps (Wine: wined3d refuses it) is too many vertices as well: what
            // test_draw_timing asks for when its 1 ms timer gives a negative difference.
            w32(ctx, OUT, 0xdead);
            ctx.memory
                .write::<[u32; 4]>(BUF, [16, 0, 0x42, 0xfff9_c004]);
            assert_eq!(
                IDirect3D3::CreateVertexBuffer(ctx, d.d3d3, BUF, OUT, 0, 0),
                0x8876_0825
            );
            assert_eq!(r32(ctx, OUT), 0xdead);
        },
    );
}

/// Each method reads and writes its own device's state, also while another device's is the
/// live one (Wine: device->stateblock_state, a state block per d3d_device): a texture stage
/// state set to the other device's value (d3d_device3_SetTextureStageState), the viewport
/// extents GetClipStatus reports (d3d_device7_GetClipStatus: the device's viewport),
/// transforms and light states.
#[test]
fn state_methods_act_on_their_own_device() {
    in_own_process(
        concat!(module_path!(), "::state_methods_act_on_their_own_device"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let a = device3(ctx, dd);
            let b = device3(ctx, dd);
            // b's viewport is 32x32 (a's 64x64).
            fill(ctx, V, 44, 0);
            w32(ctx, V, 44);
            w32(ctx, V + 12, 32);
            w32(ctx, V + 16, 32);
            for (i, x) in [16.0f32, 16.0, 1.0, 1.0, 0.0, 1.0].iter().enumerate() {
                wf(ctx, V + 20 + 4 * i as u32, *x);
            }
            assert_eq!(IDirect3DViewport3::SetViewport(ctx, b.vp, V), 0);
            assert_eq!(IDirect3DDevice3::SetCurrentViewport(ctx, b.dev, b.vp), 0);
            // D3DTSS_COLOROP: b's is D3DTOP_SELECTARG1 (2), a's the default MODULATE (4).
            assert_eq!(
                IDirect3DDevice3::SetTextureStageState(ctx, b.dev, 0, 1, 2),
                0
            );
            // a sets the value b has: a's own state changes.
            assert_eq!(
                IDirect3DDevice3::SetTextureStageState(ctx, a.dev, 0, 1, 2),
                0
            );
            assert_eq!(
                IDirect3DDevice3::SetTextureStageState(ctx, b.dev, 0, 1, 2),
                0
            );
            assert_eq!(
                IDirect3DDevice3::GetTextureStageState(ctx, a.dev, 0, 1, OUT),
                0
            );
            assert_eq!(r32(ctx, OUT), 2, "a's COLOROP");
            // b is live: a's clip status has a's viewport (maxx, maxy 64).
            assert_eq!(IDirect3DDevice3::SetRenderState(ctx, b.dev, 7, 0), 0);
            fill(ctx, MISC, 32, 0);
            assert_eq!(IDirect3DDevice3::GetClipStatus(ctx, a.dev, MISC), 0);
            assert_eq!((rf(ctx, MISC + 12), rf(ctx, MISC + 20)), (64.0, 64.0), "a");
            assert_eq!(IDirect3DDevice3::GetClipStatus(ctx, b.dev, MISC), 0);
            assert_eq!((rf(ctx, MISC + 12), rf(ctx, MISC + 20)), (32.0, 32.0), "b");
            // D3DTRANSFORMSTATE_WORLD (1) and D3DLIGHTSTATE_AMBIENT (2), each device its own.
            for (dev, x, ambient) in [(a.dev, 2.0f32, 0x0011_2233u32), (b.dev, 3.0, 0x0044_5566)] {
                fill(ctx, MAT, 64, 0);
                for i in 0..4 {
                    wf(ctx, MAT + 20 * i, x);
                }
                assert_eq!(IDirect3DDevice3::SetTransform(ctx, dev, 1, MAT), 0);
                assert_eq!(IDirect3DDevice3::SetLightState(ctx, dev, 2, ambient), 0);
            }
            for (dev, x, ambient) in [(a.dev, 2.0f32, 0x0011_2233u32), (b.dev, 3.0, 0x0044_5566)] {
                fill(ctx, MAT, 64, 0);
                assert_eq!(IDirect3DDevice3::GetTransform(ctx, dev, 1, MAT), 0);
                assert_eq!(rf(ctx, MAT), x, "world _11");
                assert_eq!(IDirect3DDevice3::GetLightState(ctx, dev, 2, OUT), 0);
                assert_eq!(r32(ctx, OUT), ambient, "ambient");
            }
        },
    );
}

/// ddraw4.c test_compute_sphere_visibility's table (16220-16231): view, projection, centre,
/// radius, D3DVIS_* flags, all Windows' answers (rows 2 and 5 are todo_wine in Wine: 0x0 and
/// 0x105 there). The rows after the table are off it, with Microsoft's d3dim.dll as the oracle:
/// its per-plane test (72d9f10c) is outside when d + r < 0, else cut when d - r < 0.5f (the
/// constant at 72d91f0c), plane k at bit 2 + 2k, fold |2 if any plane is out, else |1 if any
/// is cut. Identity matrices give unit-normal planes with d = 1 + x, 1 - x, 1 - y, 1 + y, z,
/// 1 - z, so the probes follow by hand:
/// - z = 0.5, r = 0.2: near and far d = 0.5, 0.5 - 0.2 < 0.5, cut (bits 10, 12); sides
///   d = 1, 1 - 0.2 >= 0.5, clear -> 0x1401 (Wine's |d| <= r gives 0x0: tells the rules apart).
/// - z = 1.6 or 1.4, r = 0: far d = -0.6 / -0.4 < 0, out (bit 13); near d >= 1.4, clear;
///   sides d = 1, clear -> 0x2002.
/// - view_1 x proj_1, origin, r = 1: 0x208a under both rules.
#[test]
fn compute_sphere_visibility_matches_windows() {
    in_own_process(
        concat!(
            module_path!(),
            "::compute_sphere_visibility_matches_windows"
        ),
        || {
            #[rustfmt::skip]
            const PROJ_1: [f32; 16] = [
                1.810660, 0.0, 0.0, 0.0, 0.0, 2.414213, 0.0, 0.0,
                0.0, 0.0, 1.020408, 1.0, 0.0, 0.0, -0.102041, 0.0,
            ];
            #[rustfmt::skip]
            const PROJ_2: [f32; 16] = [
                10.0, 0.0, 0.0, 0.0, 0.0, 10.0, 0.0, 0.0,
                0.0, 0.0, 10.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ];
            #[rustfmt::skip]
            const VIEW_1: [f32; 16] = [
                1.0, 0.0, 0.0, 0.0, 0.0, 0.768221, -0.640185, 0.0,
                -0.0, 0.640185, 0.768221, 0.0, -14.852037, 9.857489, 11.600972, 1.0,
            ];
            #[rustfmt::skip]
            const ID: [f32; 16] = [
                1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0,
                0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
            ];
            type Row = (&'static [f32; 16], &'static [f32; 16], [f32; 3], f32, u32);
            let rows: [Row; 18] = [
                (
                    &VIEW_1,
                    &PROJ_1,
                    [11.461533, -4.761727, -1.171646],
                    38.252632,
                    0x1555,
                ),
                (
                    &VIEW_1,
                    &PROJ_1,
                    [-3.515620, -1.560661, -12.464638],
                    4.354097,
                    0x154a,
                ),
                (
                    &VIEW_1,
                    &PROJ_1,
                    [14.290396, -2.981143, -24.311312],
                    12.500704,
                    0x1555,
                ),
                (
                    &VIEW_1,
                    &PROJ_1,
                    [1.461626, -6.093709, -13.901010],
                    17.251318,
                    0x1555,
                ),
                // todo_wine (Wine 0x0).
                (&ID, &PROJ_2, [0.0, 0.0, 0.05], 0.04, 0x1555),
                (&ID, &ID, [0.0, 0.0, 0.5], 0.5, 0x1401),
                (&ID, &ID, [0.0, 0.0, 0.0], 0.0, 0x401),
                // todo_wine (Wine 0x105).
                (&ID, &ID, [-1.0, -1.0, 0.5], 0.25, 0x1505),
                (&ID, &ID, [-20.0, 0.0, 0.5], 3.0, 0x154a),
                (&ID, &ID, [20.0, 0.0, 0.5], 3.0, 0x1562),
                (&ID, &ID, [0.0, -20.0, 0.5], 3.0, 0x1616),
                (&ID, &ID, [0.0, 20.0, 0.5], 3.0, 0x1496),
                (&ID, &ID, [0.0, 0.0, -20.0], 3.0, 0x956),
                (&ID, &ID, [0.0, 0.0, 20.0], 3.0, 0x2156),
                // Off the table: d3dim.dll's values (the first is also Wine's).
                (&VIEW_1, &PROJ_1, [0.0, 0.0, 0.0], 1.0, 0x208a),
                (&ID, &ID, [0.0, 0.0, 0.5], 0.2, 0x1401),
                (&ID, &ID, [0.0, 0.0, 1.6], 0.0, 0x2002),
                (&ID, &ID, [0.0, 0.0, 1.4], 0.0, 0x2002),
            ];
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let d = device3(ctx, dd);
            let put = |ctx: &mut Context, m: &[f32; 16]| {
                for (i, v) in m.iter().enumerate() {
                    wf(ctx, MAT + 4 * i as u32, *v);
                }
            };
            put(ctx, &ID);
            assert_eq!(IDirect3DDevice3::SetTransform(ctx, d.dev, 1, MAT), 0);
            let mut got = Vec::new();
            for (view, proj, c, r, _) in rows.iter() {
                put(ctx, view);
                assert_eq!(IDirect3DDevice3::SetTransform(ctx, d.dev, 2, MAT), 0);
                put(ctx, proj);
                assert_eq!(IDirect3DDevice3::SetTransform(ctx, d.dev, 3, MAT), 0);
                for (i, v) in c.iter().enumerate() {
                    wf(ctx, VERTS + 4 * i as u32, *v);
                }
                wf(ctx, POS, *r);
                w32(ctx, COL, 0xdead);
                let hr =
                    IDirect3DDevice3::ComputeSphereVisibility(ctx, d.dev, VERTS, POS, 1, 0, COL);
                assert_eq!(hr, 0);
                got.push(r32(ctx, COL));
            }
            let want: Vec<u32> = rows.iter().map(|r| r.4).collect();
            assert_eq!(got, want);
        },
    );
}

/// ComputeSphereVisibility answers at most 0x10_0000 spheres of a guest count (the count is
/// not trusted with a host loop): the slot past the cap keeps what was there.
#[test]
fn compute_sphere_visibility_caps_the_count() {
    in_own_process(
        concat!(module_path!(), "::compute_sphere_visibility_caps_the_count"),
        || {
            let mut ctx = setup_sized(0x300_0000);
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let d = device3(ctx, dd);
            // Zeroed centres and radii (radii alias the centres; only read), results above them.
            const CENTRES: u32 = 0x100_0000;
            const RESULTS: u32 = 0x200_0000;
            const PAST: u32 = RESULTS + 4 * 0x10_0000;
            w32(ctx, PAST, 0xdead);
            let hr = IDirect3DDevice3::ComputeSphereVisibility(
                ctx, d.dev, CENTRES, CENTRES, 0x10_0001, 0, RESULTS,
            );
            assert_eq!(hr, 0);
            assert_eq!(r32(ctx, PAST), 0xdead, "sphere 0x10_0000 was answered");
        },
    );
}

/// GetViewport and GetViewport2 want dwSize 44 (both structures' size) before anything else
/// (Windows, ddraw4.c test_viewport_object 1901-1917; Wine todo_wine copies dwSize bytes).
#[test]
fn get_viewport_checks_dw_size_first() {
    in_own_process(
        concat!(module_path!(), "::get_viewport_checks_dw_size_first"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd = new_dd(ctx);
            let d = device3(ctx, dd);
            IDirect3D3::CreateViewport(ctx, d.d3d3, OUT, 0);
            let vp = r32(ctx, OUT);
            let notset = crate::d3dim::D3DERR_VIEWPORTDATANOTSET;
            let mut got = Vec::new();
            for size in [0, 45, 43, 44] {
                fill(ctx, V, 48, 0);
                w32(ctx, V, size);
                got.push(IDirect3DViewport3::GetViewport(ctx, vp, V));
                w32(ctx, V, size);
                got.push(IDirect3DViewport3::GetViewport2(ctx, vp, V));
            }
            let bad = DDERR_INVALIDPARAMS;
            assert_eq!(got, [bad, bad, bad, bad, bad, bad, notset, notset]);
        },
    );
}

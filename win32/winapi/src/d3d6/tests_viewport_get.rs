//! IDirect3DViewport3::GetViewport and GetViewport2 return the viewport as it was set (issue
//! 1700): the D3DVIEWPORT or D3DVIEWPORT2 given, or the other version converted from it
//! (Wine: dlls/ddraw/viewport.c d3d_viewport_GetViewport, d3d_viewport_GetViewport2), never
//! invented scale or z. Windows' refusals: dwSize other than 44 is DDERR_INVALIDPARAMS
//! (dlls/ddraw/tests/ddraw4.c 1899-1916, todo_wine), nothing set is D3DERR_VIEWPORTDATANOTSET.
//! ProcessVertices into an XYZ buffer writes rhw after z too, into the next vertex
//! (dlls/ddraw/tests/ddraw7.c 985-990: Windows' result).
// provenance: wine-informed dlls/ddraw/tests/ddraw4.c test_viewport_object, ddraw7.c test_process_vertices

use super::*;
use crate::test_util::{context, in_own_process};

const VIEWPORT: u32 = 0x3020;
const ARG: u32 = 0x4200;
const OUT: u32 = 0x4300;
const D3DERR_VIEWPORTDATANOTSET: u32 = 0x8876_0305;

fn f(v: f32) -> u32 {
    v.to_bits()
}

fn get(ctx: &mut Context, version: u32) -> (u32, [u32; 11]) {
    ctx.memory
        .write::<[u32; 11]>(OUT, [44, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]);
    let hr = if version == 1 {
        IDirect3DViewport3::GetViewport(ctx, VIEWPORT, OUT)
    } else {
        IDirect3DViewport3::GetViewport2(ctx, VIEWPORT, OUT)
    };
    (hr, ctx.memory.read(OUT))
}

#[test]
fn get_viewport_returns_what_was_set() {
    in_own_process(
        concat!(module_path!(), "::get_viewport_returns_what_was_set"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            lock().viewports.entry(VIEWPORT).or_default().refs = 1;

            // Nothing set: D3DERR_VIEWPORTDATANOTSET, dwSize left (ddraw4.c 1908-1914).
            assert_eq!(get(ctx, 1).0, D3DERR_VIEWPORTDATANOTSET);
            assert_eq!(get(ctx, 2).0, D3DERR_VIEWPORTDATANOTSET);
            // A dwSize other than sizeof(D3DVIEWPORT) (ddraw4.c 1900-1906, 1915-1916).
            for size in [0, 43, 45] {
                ctx.memory.write::<u32>(OUT, size);
                assert_eq!(
                    IDirect3DViewport3::GetViewport(ctx, VIEWPORT, OUT),
                    DDERR_INVALIDPARAMS
                );
                assert_eq!(
                    IDirect3DViewport3::GetViewport2(ctx, VIEWPORT, OUT),
                    DDERR_INVALIDPARAMS
                );
            }

            // D3DVIEWPORT { 30, 40, 90, 80, dvScaleX 7, dvScaleY 2, dvMaxX 6, dvMaxY 10,
            // dvMinZ -2, dvMaxZ 3 }: GetViewport gives it back as set.
            let vp1 = [
                44,
                30,
                40,
                90,
                80,
                f(7.0),
                f(2.0),
                f(6.0),
                f(10.0),
                f(-2.0),
                f(3.0),
            ];
            ctx.memory.write(ARG, vp1);
            assert_eq!(IDirect3DViewport3::SetViewport(ctx, VIEWPORT, ARG), DD_OK);
            assert_eq!(get(ctx, 1), (DD_OK, vp1));
            // GetViewport2 converts: dvClipWidth = dwWidth / dvScaleX, dvClipX = -width / 2,
            // dvClipY = height / 2, z 0..1.
            let (cw, ch) = (90.0f32 / 7.0, 80.0f32 / 2.0);
            assert_eq!(
                get(ctx, 2),
                (
                    DD_OK,
                    [
                        44,
                        30,
                        40,
                        90,
                        80,
                        f(-cw / 2.0),
                        f(ch / 2.0),
                        f(cw),
                        f(ch),
                        f(0.0),
                        f(1.0)
                    ]
                )
            );

            // D3DVIEWPORT2 { 10, 20, 100, 200, clip 2, 3, 4, 5, dvMinZ 3, dvMaxZ -2 }: given
            // back as set (the inverted z range unclamped).
            let vp2 = [
                44,
                10,
                20,
                100,
                200,
                f(2.0),
                f(3.0),
                f(4.0),
                f(5.0),
                f(3.0),
                f(-2.0),
            ];
            ctx.memory.write(ARG, vp2);
            assert_eq!(IDirect3DViewport3::SetViewport2(ctx, VIEWPORT, ARG), DD_OK);
            assert_eq!(get(ctx, 2), (DD_OK, vp2));
            // GetViewport converts: dvScaleX = dwWidth / dvClipWidth, dvMaxX = width + x,
            // dvMaxY = dvClipY, z 0..1.
            assert_eq!(
                get(ctx, 1),
                (
                    DD_OK,
                    [
                        44,
                        10,
                        20,
                        100,
                        200,
                        f(25.0),
                        f(40.0),
                        f(6.0),
                        f(3.0),
                        f(0.0),
                        f(1.0)
                    ]
                )
            );
        },
    );
}

const SRC_VB: u32 = 0x3000;
const DST_VB: u32 = 0x3010;
const SRC_DATA: u32 = 0x4000;
const DST_DATA: u32 = 0x4100;

/// ddraw7.c 985-990: an XYZ destination gets x, y, z and then rhw, which lands on the next
/// vertex's x (the 4th vertex's rhw, 1.0, is vertex 4's x).
#[test]
fn xyz_destination_gets_rhw_after_z() {
    in_own_process(
        concat!(module_path!(), "::xyz_destination_gets_rhw_after_z"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let vb = |fvf, count, stride, data| Vb {
                refs: 1,
                fvf,
                count,
                stride,
                data,
                ..Default::default()
            };
            lock().vbs.insert(SRC_VB, vb(0x2, 2, 12, SRC_DATA));
            lock().vbs.insert(DST_VB, vb(0x2, 2, 12, DST_DATA));
            ctx.memory.write::<[f32; 6]>(SRC_DATA, [0.0; 6]);
            ctx.memory.write::<[f32; 7]>(DST_DATA, [9.0; 7]);
            // One vertex into slot 0: rhw (1.0, identity transforms) is vertex 1's x.
            assert_eq!(
                IDirect3DVertexBuffer::ProcessVertices(ctx, DST_VB, 1, 0, 1, SRC_VB, 0, 0, 0),
                DD_OK
            );
            let got: [f32; 7] = ctx.memory.read(DST_DATA);
            assert_eq!(got[3], 1.0, "{got:?}");
            assert_eq!(got[4..], [9.0; 3], "{got:?}");
        },
    );
}

/// The rhw after z is only an XYZ-only destination's: an XYZ | DIFFUSE destination's word after
/// z is its diffuse colour (Wine: dlls/wined3d/device.c process_vertices_strided writes the
/// diffuse over it).
#[test]
fn xyz_diffuse_destination_keeps_its_diffuse() {
    in_own_process(
        concat!(
            module_path!(),
            "::xyz_diffuse_destination_keeps_its_diffuse"
        ),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            let vb = |fvf, count, stride, data| Vb {
                refs: 1,
                fvf,
                count,
                stride,
                data,
                ..Default::default()
            };
            lock().vbs.insert(SRC_VB, vb(0x2, 2, 12, SRC_DATA));
            // D3DFVF_XYZ | D3DFVF_DIFFUSE: x, y, z, diffuse.
            lock().vbs.insert(DST_VB, vb(0x2 | 0x40, 2, 16, DST_DATA));
            ctx.memory.write::<[f32; 6]>(SRC_DATA, [0.0; 6]);
            ctx.memory.write::<[u32; 8]>(DST_DATA, [0xdead_beef; 8]);
            assert_eq!(
                IDirect3DVertexBuffer::ProcessVertices(ctx, DST_VB, 1, 0, 2, SRC_VB, 0, 0, 0),
                DD_OK
            );
            let got: [u32; 8] = ctx.memory.read(DST_DATA);
            // Windows writes the vertex's diffuse there (the material's colour; positions only
            // here, faked), never the rhw (1.0).
            assert_ne!(got[3], 1.0f32.to_bits(), "{got:x?}");
            assert_ne!(got[7], 1.0f32.to_bits(), "{got:x?}");
        },
    );
}

/// SetViewport and SetViewport2 refuse a dwSize other than the structure's (44) and keep
/// nothing of it (dlls/ddraw/tests/ddraw4.c 2035-2063, Windows' result; Wine: viewport.c
/// d3d_viewport_SetViewport, d3d_viewport_SetViewport2).
#[test]
fn set_viewport_refuses_a_wrong_dw_size() {
    in_own_process(
        concat!(module_path!(), "::set_viewport_refuses_a_wrong_dw_size"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            lock().viewports.entry(VIEWPORT).or_default().refs = 1;
            let vp = |size: u32| [size, 0, 0, 640, 480, 0, 0, 0, 0, 0, f(1.0)];
            for size in [0, 43, 45] {
                ctx.memory.write::<[u32; 11]>(ARG, vp(size));
                assert_eq!(
                    IDirect3DViewport3::SetViewport(ctx, VIEWPORT, ARG),
                    DDERR_INVALIDPARAMS
                );
                assert_eq!(
                    IDirect3DViewport3::SetViewport2(ctx, VIEWPORT, ARG),
                    DDERR_INVALIDPARAMS
                );
                assert_eq!(get(ctx, 1).0, D3DERR_VIEWPORTDATANOTSET);
            }
            ctx.memory.write::<[u32; 11]>(ARG, vp(44));
            assert_eq!(IDirect3DViewport3::SetViewport(ctx, VIEWPORT, ARG), DD_OK);
            assert_eq!(IDirect3DViewport3::SetViewport2(ctx, VIEWPORT, ARG), DD_OK);
        },
    );
}

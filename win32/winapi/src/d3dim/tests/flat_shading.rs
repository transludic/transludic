//! D3DRENDERSTATE_SHADEMODE FLAT on an IDirect3DDevice2, drawn by the d3d9 GL backend and read
//! back from the RGB565 target. Direct3D shades each triangle with its first vertex (Wine's
//! ddraw2.c test_shademode, lines 11106-11108: a strip's triangle i takes vertex i, a list's
//! triangle its first vertex); GL's flat varyings take the last, so the backend reorders
//! (glsl::flat_order). These cover strips, fans, lists, indexed draws, culling (the reorder
//! keeps each triangle's winding) and FLAT/GOURAUD switches inside one scene.
// provenance: clean (expected colours from Direct3D's documented first-vertex rule, as Wine's
// test_shademode checks it on Windows)

use super::*;

const RED: u16 = 0xf800;
const GREEN: u16 = 0x07e0;
const BLUE: u16 = 0x001f;
const WHITE: u16 = 0xffff;
const IDX: u32 = 0x3800;

/// A D3DTLVERTEX at pixel (x, y) of colour `c` (A8R8G8B8).
fn tl(x: f32, y: f32, c: u32) -> [u32; 8] {
    [f(x), f(y), f(0.5), f(1.0), c, 0, 0, 0]
}

/// The 64x64 strip quad of Wine's test_shademode in pixels: v0 bottom-left red, v1 top-left
/// green, v2 bottom-right blue, v3 top-right white. Triangle 0 (v0 v1 v2) is the lower-left
/// half (y > x), triangle 1 the upper-right; both are clockwise on screen.
fn strip_quad() -> [[u32; 8]; 4] {
    [
        tl(0.0, 64.0, 0xffff_0000),
        tl(0.0, 0.0, 0xff00_ff00),
        tl(64.0, 64.0, 0xff00_00ff),
        tl(64.0, 0.0, 0xffff_ffff),
    ]
}

struct Dev {
    dev: u32,
    rt: u32,
    vp: u32,
}

fn device(ctx: &mut Context) -> Dev {
    DirectDrawCreate(ctx, 0, OUT, 0);
    let dd = r32(ctx, OUT);
    IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 8);
    let (dev, rt, vp) = bridge_device(ctx, dd, None);
    IDirect3DDevice2::SetRenderState(ctx, dev, 7, 0); // ZENABLE
    IDirect3DDevice2::SetRenderState(ctx, dev, 28, 0); // FOGENABLE
    Dev { dev, rt, vp }
}

/// The target's pixels at `pts`.
fn pixels(ctx: &mut Context, rt: u32, pts: &[(u32, u32)]) -> Vec<u16> {
    fill(ctx, DESC, 108, 0);
    w32(ctx, DESC, 108);
    assert_eq!(IDirectDrawSurface::Lock(ctx, rt, 0, DESC, 1, 0) as u32, 0);
    let (pitch, bits) = (r32(ctx, DESC + 16), r32(ctx, DESC + 36));
    let out = pts
        .iter()
        .map(|&(x, y)| ctx.memory.read::<u16>(bits + y * pitch + 2 * x))
        .collect();
    IDirectDrawSurface::Unlock(ctx, rt, 0);
    out
}

/// Draws `verts` as `prim` (D3DPRIMITIVETYPE; indexed when `indices` is given) with SHADEMODE
/// `shade` and CULLMODE `cull` in a scene of its own, after a clear to black; returns the pixels
/// at (8, 40) (lower-left half) and (40, 8) (upper-right half).
fn draw(
    ctx: &mut Context,
    d: &Dev,
    prim: u32,
    verts: &[[u32; 8]],
    indices: Option<&[u16]>,
    shade: u32,
    cull: u32,
) -> Vec<u16> {
    clear_rt(ctx, d.vp);
    put_verts(ctx, VERTS, verts);
    IDirect3DDevice2::SetRenderState(ctx, d.dev, 9, shade); // SHADEMODE
    IDirect3DDevice2::SetRenderState(ctx, d.dev, 22, cull); // CULLMODE
    IDirect3DDevice2::BeginScene(ctx, d.dev);
    let n = verts.len() as u32;
    let hr = match indices {
        None => IDirect3DDevice2::DrawPrimitive(ctx, d.dev, prim, 3, VERTS, n, 0),
        Some(ix) => {
            for (i, v) in ix.iter().enumerate() {
                ctx.memory.write::<u16>(IDX + 2 * i as u32, *v);
            }
            IDirect3DDevice2::DrawIndexedPrimitive(
                ctx,
                d.dev,
                prim,
                3,
                VERTS,
                n,
                IDX,
                ix.len() as u32,
                0,
            )
        }
    };
    assert_eq!(hr, 0);
    IDirect3DDevice2::EndScene(ctx, d.dev);
    pixels(ctx, d.rt, &[(8, 40), (40, 8)])
}

const FLAT: u32 = 1;
const GOURAUD: u32 = 2;
const CULL_NONE: u32 = 1;
const CULL_CW: u32 = 2;
const CULL_CCW: u32 = 3;

#[test]
fn flat_strips_fans_lists_and_indexed_take_the_first_vertex() {
    in_own_process(
        concat!(
            module_path!(),
            "::flat_strips_fans_lists_and_indexed_take_the_first_vertex"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let d = device(ctx);
            let q = strip_quad();
            // Strip (D3DPT_TRIANGLESTRIP 5): triangle 0 vertex 0, triangle 1 vertex 1.
            assert_eq!(draw(ctx, &d, 5, &q, None, FLAT, CULL_NONE), [RED, GREEN]);
            // Gouraud blends: neither half is one vertex's colour.
            let g = draw(ctx, &d, 5, &q, None, GOURAUD, CULL_NONE);
            assert!(
                g.iter().all(|p| ![RED, GREEN, BLUE, WHITE, 0].contains(p)),
                "gouraud {g:x?}"
            );
            // List (4): each triangle its first vertex; (v1 v2 v0) then (v2 v1 v3).
            let list = [q[1], q[2], q[0], q[2], q[1], q[3]];
            assert_eq!(
                draw(ctx, &d, 4, &list, None, FLAT, CULL_NONE),
                [GREEN, BLUE]
            );
            // Indexed list and indexed strip: the first index's vertex.
            let il = [1u16, 2, 0, 2, 1, 3];
            assert_eq!(
                draw(ctx, &d, 4, &q, Some(&il), FLAT, CULL_NONE),
                [GREEN, BLUE]
            );
            assert_eq!(
                draw(ctx, &d, 5, &q, Some(&[0, 1, 2, 3]), FLAT, CULL_NONE),
                [RED, GREEN]
            );
            // An indexed strip starting elsewhere: (3 2 1) is the upper-right triangle shaded
            // by vertex 3, (2 1 0) the lower-left by vertex 2.
            assert_eq!(
                draw(ctx, &d, 5, &q, Some(&[3, 2, 1, 0]), FLAT, CULL_NONE),
                [BLUE, WHITE]
            );
            // Fan (6) around the top-left corner: v0 top-left red, v1 top-right green, v2
            // bottom-right blue, v3 bottom-left white. Triangle i takes vertex i + 1: the
            // upper-right half (v0 v1 v2) green, the lower-left (v0 v2 v3) blue.
            let fan = [
                tl(0.0, 0.0, 0xffff_0000),
                tl(64.0, 0.0, 0xff00_ff00),
                tl(64.0, 64.0, 0xff00_00ff),
                tl(0.0, 64.0, 0xffff_ffff),
            ];
            assert_eq!(draw(ctx, &d, 6, &fan, None, FLAT, CULL_NONE), [BLUE, GREEN]);
            assert_eq!(
                draw(ctx, &d, 6, &fan, Some(&[0, 1, 2, 3]), FLAT, CULL_NONE),
                [BLUE, GREEN]
            );
        },
    );
}

/// The reorder keeps every triangle's winding: the clockwise strip, list and fan triangles stay
/// drawn under D3DCULL_CCW and are all culled under D3DCULL_CW, as with Gouraud shading.
#[test]
fn flat_reorder_keeps_the_winding_for_culling() {
    in_own_process(
        concat!(
            module_path!(),
            "::flat_reorder_keeps_the_winding_for_culling"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let d = device(ctx);
            let q = strip_quad();
            let fan = [
                tl(0.0, 0.0, 0xffff_0000),
                tl(64.0, 0.0, 0xff00_ff00),
                tl(64.0, 64.0, 0xff00_00ff),
                tl(0.0, 64.0, 0xffff_ffff),
            ];
            let list = [q[1], q[2], q[0], q[2], q[1], q[3]];
            let cases: [(u32, &[[u32; 8]], [u16; 2]); 3] = [
                (5, &q, [RED, GREEN]),
                (4, &list, [GREEN, BLUE]),
                (6, &fan, [BLUE, GREEN]),
            ];
            for (prim, v, flat) in cases {
                assert_eq!(
                    draw(ctx, &d, prim, v, None, FLAT, CULL_CCW),
                    flat,
                    "prim {prim}"
                );
                assert_eq!(
                    draw(ctx, &d, prim, v, None, FLAT, CULL_CW),
                    [0, 0],
                    "prim {prim}"
                );
                assert_eq!(
                    draw(ctx, &d, prim, v, None, GOURAUD, CULL_CW),
                    [0, 0],
                    "gouraud prim {prim}"
                );
            }
        },
    );
}

/// FLAT, GOURAUD and FLAT again inside one scene: each draw shades as its own state says (the
/// program and the vertex order follow the state per draw).
#[test]
fn shade_mode_switches_within_a_scene() {
    in_own_process(
        concat!(module_path!(), "::shade_mode_switches_within_a_scene"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let d = device(ctx);
            // Three strips side by side, columns 0-20, 22-42 and 44-63, each with the strip
            // quad's colours (v0 bottom-left red, v1 top-left green, v2 bottom-right blue).
            let strip = |x0: f32, x1: f32| {
                [
                    tl(x0, 64.0, 0xffff_0000),
                    tl(x0, 0.0, 0xff00_ff00),
                    tl(x1, 64.0, 0xff00_00ff),
                    tl(x1, 0.0, 0xffff_ffff),
                ]
            };
            clear_rt(ctx, d.vp);
            IDirect3DDevice2::SetRenderState(ctx, d.dev, 22, CULL_NONE);
            IDirect3DDevice2::BeginScene(ctx, d.dev);
            for (i, (x0, x1, shade)) in
                [(0.0, 20.0, FLAT), (22.0, 42.0, GOURAUD), (44.0, 64.0, FLAT)]
                    .into_iter()
                    .enumerate()
            {
                let at = VERTS + 0x100 * i as u32;
                put_verts(ctx, at, &strip(x0, x1));
                IDirect3DDevice2::SetRenderState(ctx, d.dev, 9, shade);
                assert_eq!(
                    IDirect3DDevice2::DrawPrimitive(ctx, d.dev, 5, 3, at, 4, 0),
                    0
                );
            }
            IDirect3DDevice2::EndScene(ctx, d.dev);
            // Lower-left triangles near each strip's bottom-left corner.
            let p = pixels(ctx, d.rt, &[(2, 56), (24, 56), (46, 56)]);
            assert_eq!(p[0], RED, "first flat strip {p:x?}");
            assert!(
                ![RED, GREEN, BLUE, WHITE, 0].contains(&p[1]),
                "gouraud strip {p:x?}"
            );
            assert_eq!(p[2], RED, "second flat strip {p:x?}");
        },
    );
}

/// A garbage primitive count under FLAT (the program's: d3d9 PrimitiveCount): past
/// MaxPrimitiveCount refused; at it, a range that isn't guest memory, an unbound stream or
/// stride 0 skip the draw with no panic or huge allocation, and the next good draw renders.
#[test]
fn flat_garbage_count_skips_the_draw() {
    in_own_process(
        concat!(module_path!(), "::flat_garbage_count_skips_the_draw"),
        || {
            use crate::d3d9::IDirect3DDevice9 as D9;
            let mut ctx = setup();
            let ctx = &mut ctx;
            let d = device(ctx);
            // A good flat draw first: it leaves the d3d9 device's FVF at D3DTLVERTEX's.
            assert_eq!(
                draw(ctx, &d, 5, &strip_quad(), None, FLAT, CULL_NONE),
                [RED, GREEN]
            );
            clear_rt(ctx, d.vp);
            for (i, v) in [0u16, 1, 2, 3].iter().enumerate() {
                ctx.memory.write::<u16>(IDX + 2 * i as u32, *v);
            }
            IDirect3DDevice2::BeginScene(ctx, d.dev);
            assert_eq!(D9::SetRenderState(ctx, 0, 9, FLAT), 0);
            // Past MaxPrimitiveCount (0xffffff): refused, D3DERR_INVALIDCALL.
            for prim in [4u32, 5, 6] {
                for stride in [32u32, 0] {
                    for count in [0x0100_0000u32, 0x2000_0000, u32::MAX] {
                        assert_eq!(
                            D9::DrawPrimitiveUP(ctx, 0, prim, count, VERTS, stride),
                            0x8876_086c
                        );
                        assert_eq!(
                            D9::DrawIndexedPrimitiveUP(
                                ctx, 0, prim, 0, 4, count, IDX, 101, VERTS, stride
                            ),
                            0x8876_086c
                        );
                        assert_eq!(D9::DrawPrimitive(ctx, 0, prim, 0, count), 0x8876_086c);
                    }
                    // At the cap: the vertex range (stride 32, and stride 0 read as 1 byte a
                    // vertex) isn't guest memory: skipped. 101: D3DFMT_INDEX16.
                    let max = 0x00ff_ffff;
                    assert_eq!(D9::DrawPrimitiveUP(ctx, 0, prim, max, VERTS, stride), 0);
                    assert_eq!(
                        D9::DrawIndexedPrimitiveUP(
                            ctx, 0, prim, 0, 4, max, IDX, 101, VERTS, stride
                        ),
                        0
                    );
                    // Stream 0 unbound (the UP draw unset it): no vertex data, skipped.
                    assert_eq!(D9::DrawPrimitive(ctx, 0, prim, 0, max), 0);
                }
            }
            IDirect3DDevice2::EndScene(ctx, d.dev);
            assert_eq!(
                pixels(ctx, d.rt, &[(8, 40), (40, 8)]),
                [0, 0],
                "garbage draws skipped"
            );
            assert_eq!(
                draw(ctx, &d, 5, &strip_quad(), None, FLAT, CULL_NONE),
                [RED, GREEN]
            );
        },
    );
}

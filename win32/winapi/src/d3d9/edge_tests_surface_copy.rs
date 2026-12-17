//! UpdateSurface rectangles and LockRect's dirty rectangle.

use super::*;
use crate::test_util::{context, in_own_process};

/// UpdateSurface's rows: the source rectangle at the destination point, each surface at its
/// own pitch; DXT rectangles in whole blocks; a rectangle outside either surface, empty or off
/// the block edges copies nothing (D3DERR_INVALIDCALL), as in wined3d.
#[test]
fn update_surface_rects() {
    // 8x8 A8R8G8B8 (pitch 32) to 16x4 (pitch 64): rect (2,1)-(5,3) at (10,2).
    let rows = surface_copy(
        D3DFMT_A8R8G8B8,
        (8, 8),
        (16, 4),
        Some([2, 1, 5, 3]),
        Some([10, 2]),
    )
    .unwrap();
    assert_eq!(
        rows,
        vec![(32 + 8, 2 * 64 + 40, 12), (64 + 8, 3 * 64 + 40, 12)]
    );
    // No rect: the whole source at the point, which must fit (Wine: d3d9_device_UpdateSurface;
    // dlls/d3d9/tests/visual.c test_updatesurface_blocks: a 64x64 level into 32x32 fails, a
    // 32x32 one into 64x64 copies).
    assert!(surface_copy(D3DFMT_A8R8G8B8, (8, 8), (16, 4), None, Some([12, 1])).is_none());
    assert!(surface_copy(D3DFMT_DXT1, (64, 64), (32, 32), None, None).is_none());
    let rows = surface_copy(D3DFMT_DXT1, (32, 32), (64, 64), None, None).unwrap();
    assert_eq!(rows.len(), 8);
    assert_eq!(rows[1], (64, 128, 64));
    // DXT1: 4x4 blocks of 8 bytes; a 16x16 surface's pitch is 32.
    let rows = surface_copy(
        D3DFMT_DXT1,
        (16, 16),
        (16, 16),
        Some([4, 8, 12, 16]),
        Some([0, 4]),
    )
    .unwrap();
    assert_eq!(rows, vec![(2 * 32 + 8, 32, 16), (3 * 32 + 8, 2 * 32, 16)]);
    // A partial block at the surface's own edge is allowed.
    assert!(
        surface_copy(
            D3DFMT_DXT1,
            (6, 6),
            (6, 6),
            Some([4, 4, 6, 6]),
            Some([4, 4])
        )
        .is_some()
    );
    for (rect, point) in [
        (Some([2, 1, 9, 3]), None),         // past the source's right edge
        (Some([2, 1, 2, 3]), None),         // empty
        (Some([0, 0, 8, 8]), Some([9, 0])), // past the destination
        (Some([-1, 0, 4, 4]), None),
        (Some([0, 0, 4, 4]), Some([-1, 0])),
    ] {
        assert!(
            surface_copy(D3DFMT_A8R8G8B8, (8, 8), (16, 4), rect, point).is_none(),
            "{rect:?} {point:?}"
        );
    }
    assert!(surface_copy(D3DFMT_DXT1, (16, 16), (16, 16), Some([2, 0, 8, 4]), None).is_none());
}

/// UpdateSurface copies the rectangle's texels only, at the point; formats must match.
#[test]
fn update_surface_copies_rect() {
    in_own_process(
        concat!(module_path!(), "::update_surface_copies_rect"),
        || {
            let mut ctx = context();
            let (rect, point) = (0x2100, 0x2200);
            let mut n = 0x9000_0010;
            let mut make = |w, h, f| {
                n += 1;
                let mut o = surface(w, h, f, 0, 2, 0);
                o.data = 0x8000 + (n - 0x9000_0010) * 0x1000;
                let data = o.data;
                lock().objects.insert(n, o);
                (n, data)
            };
            let (src, sd) = make(4, 4, D3DFMT_A8R8G8B8);
            let (dst, dd) = make(8, 2, D3DFMT_A8R8G8B8);
            let (other, _) = make(8, 2, D3DFMT_X8R8G8B8);
            for i in 0..16u32 {
                ctx.memory.write::<u32>(sd + 4 * i, 0x100 + i);
            }
            ctx.memory.write::<[i32; 4]>(rect, [1, 2, 3, 4]);
            ctx.memory.write::<[i32; 2]>(point, [5, 0]);
            assert_eq!(
                IDirect3DDevice9::UpdateSurface(&mut ctx, 0, src, rect, dst, point),
                S_OK
            );
            let px = |ctx: &Context, x: u32, y: u32| ctx.memory.read::<u32>(dd + y * 32 + x * 4);
            assert_eq!(
                [
                    px(&ctx, 5, 0),
                    px(&ctx, 6, 0),
                    px(&ctx, 5, 1),
                    px(&ctx, 6, 1)
                ],
                [0x109, 0x10a, 0x10d, 0x10e]
            );
            assert_eq!([px(&ctx, 4, 0), px(&ctx, 7, 0), px(&ctx, 0, 1)], [0, 0, 0]);
            assert_eq!(
                IDirect3DDevice9::UpdateSurface(&mut ctx, 0, src, 0, other, 0),
                D3DERR_INVALIDCALL
            );
        },
    );
}

/// LockRect's dirty rectangle: clamped into the surface and out to whole DXT blocks; locks
/// since the upload unite; a lock of the whole surface (no rectangle) is all of it.
#[test]
fn lock_dirty_rect() {
    assert_eq!(
        lock_extent(D3DFMT_A8R8G8B8, 64, 32, [8, 4, 24, 6]),
        [8, 4, 24, 6]
    );
    assert_eq!(
        lock_extent(D3DFMT_A8R8G8B8, 64, 32, [-5, 30, 100, 40]),
        [0, 30, 64, 32]
    );
    assert_eq!(
        lock_extent(D3DFMT_DXT1, 64, 32, [5, 6, 9, 10]),
        [4, 4, 12, 12]
    );
    assert_eq!(lock_extent(D3DFMT_DXT1, 6, 6, [5, 5, 6, 6]), [4, 4, 6, 6]);
    let nothing = Some([0; 4]);
    assert_eq!(
        union_rect(nothing, Some([8, 4, 24, 6])),
        Some([8, 4, 24, 6])
    );
    assert_eq!(
        union_rect(Some([8, 4, 24, 6]), Some([0, 10, 4, 12])),
        Some([0, 4, 24, 12])
    );
    assert_eq!(union_rect(Some([8, 4, 24, 6]), None), None);
    assert_eq!(union_rect(None, Some([8, 4, 24, 6])), None);
    assert_eq!(union_rect(nothing, None), None);
}

/// UpdateTexture (Wine's visual.c test_updatetexture case 10, device.c test_update_texture_pool):
/// a source larger than the destination starts at the level of the destination's size (an 8x4
/// source's level 1 into a 4x2 destination's level 0); only a system-memory source into a
/// default-pool destination is accepted.
#[test]
fn update_texture_skips_larger_source_levels() {
    in_own_process(
        concat!(
            module_path!(),
            "::update_texture_skips_larger_source_levels"
        ),
        || {
            let mut ctx = context();
            let mut next = 0x9100_0000u32;
            let mut data = 0x8000u32;
            let mut make = |w: u32, h: u32, levels: u32, pool: u32| {
                next += 0x100;
                let tex = next;
                let mut children = Vec::new();
                for l in 0..levels {
                    let mut o = surface(
                        (w >> l).max(1),
                        (h >> l).max(1),
                        D3DFMT_A8R8G8B8,
                        0,
                        pool,
                        tex,
                    );
                    o.data = data;
                    data += 0x1000;
                    let id = tex + 1 + l;
                    children.push((id, o.data));
                    lock().objects.insert(id, o);
                }
                let parent = Object {
                    kind: Some(Kind::Texture),
                    width: w,
                    height: h,
                    depth: 1,
                    format: D3DFMT_A8R8G8B8,
                    pool,
                    children: children.iter().map(|c| c.0).collect(),
                    ..Default::default()
                };
                lock().objects.insert(tex, parent);
                (tex, children)
            };
            let (src, sl) = make(8, 4, 4, 2);
            let (dst, dl) = make(4, 2, 2, 0);
            let (managed, _) = make(8, 4, 4, 1);
            for (l, (_, at)) in sl.iter().enumerate() {
                for i in 0..32u32 {
                    ctx.memory.write::<u32>(at + 4 * i, 0x1000 * l as u32 + i);
                }
            }
            assert_eq!(IDirect3DDevice9::UpdateTexture(&mut ctx, 0, src, dst), S_OK);
            // Destination level 0 (4x2) is source level 1, level 1 (2x1) source level 2.
            for i in 0..8u32 {
                assert_eq!(ctx.memory.read::<u32>(dl[0].1 + 4 * i), 0x1000 + i);
            }
            for i in 0..2u32 {
                assert_eq!(ctx.memory.read::<u32>(dl[1].1 + 4 * i), 0x2000 + i);
            }
            assert_eq!(
                IDirect3DDevice9::UpdateTexture(&mut ctx, 0, managed, dst),
                D3DERR_INVALIDCALL
            );
            assert_eq!(
                IDirect3DDevice9::UpdateTexture(&mut ctx, 0, src, managed),
                D3DERR_INVALIDCALL
            );
        },
    );
}

/// UpdateTexture between formats or sizes that differ (Wine's visual.c test_updatetexture):
/// Windows takes all of these (wined3d's refusal is todo_wine). A8R8G8B8 into X8R8G8B8 (case
/// 12) is the same bytes; A8R8G8B8 into R5G6B5 (case 14: converted on AMD, nothing on Nvidia)
/// and a 4x4 source into an 8x8 destination (case 9) are copied as memory here, which the
/// faked log says.
#[test]
fn update_texture_mismatch_logged() {
    in_own_process(
        concat!(module_path!(), "::update_texture_mismatch_logged"),
        || {
            let mut ctx = context();
            let mut next = 0x9200_0000u32;
            let mut data = 0x8000u32;
            let mut make = |w: u32, levels: u32, format: u32, pool: u32| {
                next += 0x100;
                let tex = next;
                let mut children = Vec::new();
                for l in 0..levels {
                    let mut o = surface((w >> l).max(1), (w >> l).max(1), format, 0, pool, tex);
                    o.data = data;
                    data += 0x400; // (A level is at most 8x8x4 bytes; the test memory is small.)
                    let id = tex + 1 + l;
                    children.push((id, o.data));
                    lock().objects.insert(id, o);
                }
                let parent = Object {
                    kind: Some(Kind::Texture),
                    width: w,
                    height: w,
                    depth: 1,
                    format,
                    pool,
                    children: children.iter().map(|c| c.0).collect(),
                    ..Default::default()
                };
                lock().objects.insert(tex, parent);
                (tex, children)
            };
            let logged = |what: &str| {
                crate::faked::snapshot()
                    .iter()
                    .any(|(_, area, w, _)| *area == "d3d9" && w.starts_with(what))
            };
            const FORMATS: &str = "UpdateTexture between different formats";
            const SIZES: &str = "UpdateTexture between different level sizes";
            // Case 12: the same bytes, nothing faked.
            let (src, sl) = make(8, 4, D3DFMT_A8R8G8B8, 2);
            let (dst, dl) = make(8, 4, D3DFMT_X8R8G8B8, 0);
            ctx.memory.write::<u32>(sl[0].1, 0x80ff_7f00);
            assert_eq!(IDirect3DDevice9::UpdateTexture(&mut ctx, 0, src, dst), S_OK);
            assert_eq!(ctx.memory.read::<u32>(dl[0].1), 0x80ff_7f00);
            assert!(!logged(FORMATS) && !logged(SIZES));
            // Case 9: a 4x4 source into an 8x8 destination, one level each.
            let (src, _) = make(4, 1, D3DFMT_A8R8G8B8, 2);
            let (dst, _) = make(8, 1, D3DFMT_A8R8G8B8, 0);
            assert_eq!(IDirect3DDevice9::UpdateTexture(&mut ctx, 0, src, dst), S_OK);
            assert!(logged(SIZES) && !logged(FORMATS));
            // Case 14: A8R8G8B8 into R5G6B5.
            let (src, _) = make(8, 4, D3DFMT_A8R8G8B8, 2);
            let (dst, _) = make(8, 4, D3DFMT_R5G6B5, 0);
            assert_eq!(IDirect3DDevice9::UpdateTexture(&mut ctx, 0, src, dst), S_OK);
            assert!(logged(FORMATS));
        },
    );
}

/// Wine's d3d9_texture_init (device.c test_lockrect_invalid): no texture takes D3DUSAGE_WRITEONLY.
#[test]
fn texture_usage_writeonly_refused() {
    assert!(!autogen_check(false, 1, 8, 0));
    assert!(!autogen_check(true, 1, 8, 1));
    assert!(autogen_check(false, 1, 0, 0));
}

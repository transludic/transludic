//! LockRect/LockBox/buffer Lock bounds and nested locks (issues 1044, 1045), against Wine's
//! d3d9 tests (dlls/d3d9/tests/device.c test_lockrect_invalid, test_lockbox_invalid) and
//! wined3d's map (device.c wined3d_device_context_map, buffer.c/texture.c sub_resource_map).

use super::*;
use crate::test_util::{context, in_own_process};

const DATA: u32 = 0x0010_0000;

fn put(this: u32, mut o: Object, kind: Kind) {
    o.kind = Some(kind);
    o.data = DATA;
    lock().objects.insert(this, o);
}

/// LockRect of a 128x128 A8R8G8B8 surface: a rectangle outside it maps anyway at Wine's
/// unsigned 32-bit offset (Windows XP behaviour), and a second lock before UnlockRect is
/// D3DERR_INVALIDCALL with the D3DLOCKED_RECT untouched.
#[test]
fn lock_rect_bounds_and_nesting() {
    in_own_process(
        concat!(module_path!(), "::lock_rect_bounds_and_nesting"),
        || {
            let mut ctx = context();
            let s = 0x9200_0001;
            put(
                s,
                surface(128, 128, D3DFMT_A8R8G8B8, 0, 2, 0),
                Kind::Surface,
            );
            let (out, rect) = (0x2000, 0x2100);
            let lock_at = |ctx: &mut Context, r: [i32; 4]| {
                ctx.memory.write::<[i32; 4]>(rect, r);
                ctx.memory
                    .write::<[u32; 2]>(out, [0xdead_beef, 0xdead_beef]);
                let hr = IDirect3DSurface9::LockRect(ctx, s, out, rect, 0);
                (hr, ctx.memory.read::<[u32; 2]>(out))
            };
            // test_lockrect_invalid's rectangles: all lock, at top * pitch + left * 4.
            for r in [
                [60, 60, 68, 68],
                [-8, 60, 0, 68],
                [60, -8, 68, 0],
                [-16, 60, -8, 68],
                [60, 60, 136, 68],
                [136, 60, 144, 68],
                [60, 136, 68, 144],
            ] {
                let (hr, [pitch, bits]) = lock_at(&mut ctx, r);
                assert_eq!(hr, S_OK, "{r:?}");
                assert_eq!(pitch, 512);
                let want = (r[1] as u32)
                    .wrapping_mul(512)
                    .wrapping_add((r[0] as u32).wrapping_mul(4));
                assert_eq!(bits.wrapping_sub(DATA), want, "{r:?}");
                IDirect3DSurface9::UnlockRect(&mut ctx, s);
            }
            // Locked twice: refused, the output left as it was.
            assert_eq!(lock_at(&mut ctx, [0, 0, 8, 8]).0, S_OK);
            let (hr, got) = lock_at(&mut ctx, [0, 0, 8, 8]);
            assert_eq!(hr, D3DERR_INVALIDCALL);
            assert_eq!(got, [0xdead_beef, 0xdead_beef]);
            assert_eq!(IDirect3DSurface9::UnlockRect(&mut ctx, s), S_OK);
            assert_eq!(lock_at(&mut ctx, [0, 0, 8, 8]).0, S_OK);
            assert_eq!(IDirect3DSurface9::UnlockRect(&mut ctx, s), S_OK);
            // Not locked: D3DERR_INVALIDCALL for a plain surface (test_lockrect_invalid).
            assert_eq!(
                IDirect3DSurface9::UnlockRect(&mut ctx, s),
                D3DERR_INVALIDCALL
            );
        },
    );
}

/// A DEFAULT-pool DXT surface refuses a rectangle off its blocks or outside it (Wine:
/// wined3d_device_context_map refuses a bad box of a block format without CPU access); a
/// MANAGED one maps it anyway. A 2D texture's level answers D3D_OK to an UnlockRect with
/// nothing locked (test_lockrect_invalid).
#[test]
fn lock_rect_dxt_default_pool() {
    in_own_process(
        concat!(module_path!(), "::lock_rect_dxt_default_pool"),
        || {
            let mut ctx = context();
            let (def, man, tex, out, rect) =
                (0x9200_0011, 0x9200_0012, 0x9200_0013, 0x2000, 0x2100);
            put(
                def,
                surface(16, 16, D3DFMT_DXT1, 0, D3DPOOL_DEFAULT, 0),
                Kind::Surface,
            );
            put(man, surface(16, 16, D3DFMT_DXT1, 0, 1, tex), Kind::Surface);
            put(tex, surface(16, 16, D3DFMT_DXT1, 0, 1, 0), Kind::Texture);
            for (r, ok) in [
                ([0, 0, 4, 4], true),
                ([4, 4, 16, 16], true),
                ([1, 0, 4, 4], false),
                ([0, 0, 3, 4], false),
                ([0, 0, 20, 4], false),
            ] {
                for (s, managed) in [(def, false), (man, true)] {
                    ctx.memory.write::<[i32; 4]>(rect, r);
                    let hr = IDirect3DSurface9::LockRect(&mut ctx, s, out, rect, 0);
                    let want = if ok || managed {
                        S_OK
                    } else {
                        D3DERR_INVALIDCALL
                    };
                    assert_eq!(hr, want, "{r:?} managed {managed}");
                    if hr == S_OK {
                        assert_eq!(IDirect3DSurface9::UnlockRect(&mut ctx, s), S_OK);
                    }
                }
            }
            assert_eq!(IDirect3DSurface9::UnlockRect(&mut ctx, man), S_OK);
        },
    );
}

/// LockBox of a 4x4x2 volume: test_lockbox_invalid's boxes, a box far past the volume (which
/// overflowed front * slice pitch), nested locks and an UnlockBox with nothing locked; a failed
/// lock's D3DLOCKED_BOX has pBits NULL (test_volume_locking).
#[test]
fn lock_box_bounds_and_nesting() {
    in_own_process(
        concat!(module_path!(), "::lock_box_bounds_and_nesting"),
        || {
            let mut ctx = context();
            let v = 0x9200_0002;
            let mut o = surface(4, 4, D3DFMT_A8R8G8B8, 0, 1, 0);
            o.depth = 2;
            o.size *= 2;
            put(v, o, Kind::Volume);
            let (out, bx) = (0x2000, 0x2100);
            let lock_at = |ctx: &mut Context, b: [u32; 6]| {
                ctx.memory.write::<[u32; 6]>(bx, b);
                ctx.memory.write::<[u32; 3]>(out, [1, 2, 3]);
                let hr = IDirect3DVolume9::LockBox(ctx, v, out, bx, 0);
                (hr, ctx.memory.read::<[u32; 3]>(out))
            };
            // D3DBOX: Left, Top, Right, Bottom, Front, Back.
            for (b, ok) in [
                ([0, 0, 2, 2, 0, 1], true),
                ([0, 0, 4, 4, 0, 1], true),
                ([1, 1, 3, 3, 1, 2], true),
                ([0, 0, 0, 4, 0, 1], false),
                ([0, 0, 4, 0, 0, 1], false),
                ([0, 0, 4, 4, 1, 1], false),
                ([4, 0, 0, 4, 0, 1], false),
                ([0, 4, 4, 0, 0, 1], false),
                ([0, 0, 4, 4, 1, 0], false),
                ([0, 0, 8, 4, 0, 1], false),
                ([0, 0, 4, 8, 0, 1], false),
                ([0, 0, 4, 4, 0, 3], false),
                ([8, 0, 16, 4, 0, 1], false),
                ([0, 8, 4, 16, 0, 1], false),
                ([0, 0, 4, 4, 2, 4], false),
                ([0, 0, 4, 4, 0x10000, 0x10001], false),
            ] {
                let (hr, [row, slice, bits]) = lock_at(&mut ctx, b);
                if ok {
                    assert_eq!(hr, S_OK, "{b:?}");
                    assert_eq!((row, slice), (16, 64));
                    assert_eq!(bits - DATA, b[4] * 64 + b[1] * 16 + b[0] * 4, "{b:?}");
                    assert_eq!(IDirect3DVolume9::UnlockBox(&mut ctx, v), S_OK);
                } else {
                    assert_eq!(hr, D3DERR_INVALIDCALL, "{b:?}");
                    // A failed lock writes pBits NULL (test_volume_locking); the pitches are
                    // left undefined.
                    let _ = (row, slice);
                    assert_eq!(bits, 0, "{b:?}");
                }
            }
            assert_eq!(lock_at(&mut ctx, [0, 0, 2, 2, 0, 1]).0, S_OK);
            assert_eq!(
                lock_at(&mut ctx, [0, 0, 2, 2, 0, 1]),
                (D3DERR_INVALIDCALL, [16, 64, 0])
            );
            assert_eq!(IDirect3DVolume9::UnlockBox(&mut ctx, v), S_OK);
            assert_eq!(IDirect3DVolume9::UnlockBox(&mut ctx, v), D3DERR_INVALIDCALL);
        },
    );
}

/// Vertex/index buffer Lock past the end: S_OK and base + offset in 32-bit pointer math, as
/// wined3d's buffer map (no panic on an offset that wraps).
#[test]
fn buffer_lock_offsets_wrap() {
    in_own_process(
        concat!(module_path!(), "::buffer_lock_offsets_wrap"),
        || {
            let mut ctx = context();
            let (vb, ib, out) = (0x9200_0003, 0x9200_0004, 0x2000);
            let buf = Object {
                size: 256,
                ..Default::default()
            };
            put(vb, buf.clone(), Kind::VertexBuffer);
            put(ib, buf, Kind::IndexBuffer);
            for off in [0u32, 512, 0xffff_fff0] {
                assert_eq!(
                    IDirect3DVertexBuffer9::Lock(&mut ctx, vb, off, 16, out, 0),
                    S_OK
                );
                assert_eq!(ctx.memory.read::<u32>(out), DATA.wrapping_add(off));
                assert_eq!(
                    IDirect3DIndexBuffer9::Lock(&mut ctx, ib, off, 16, out, 0),
                    S_OK
                );
                assert_eq!(ctx.memory.read::<u32>(out), DATA.wrapping_add(off));
            }
            assert!(
                lock().objects[&vb]
                    .locked
                    .iter()
                    .all(|&(o, l)| o + l <= 256)
            );
        },
    );
}

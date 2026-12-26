//! D3DXLoadSurfaceFromMemory with a P8 source and no palette (issue 990).

use super::*;
use crate::d3d9::{self, IDirect3DSurface9};
use crate::test_util::{context, in_own_process};
use runtime::Context;

const SRC: u32 = 0x2000;
const RECT: u32 = 0x3000;
const LOCKED: u32 = 0x3020;
const D3DFMT_A8R8G8B8: u32 = 21;
const D3DFMT_P8: u32 = 41;
const NONE: u32 = 1;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::Heap::new(0x9000, 0x6000);
    ctx
}

fn surface(id: u32, w: u32, h: u32, format: u32) -> u32 {
    d3d9::lock()
        .objects
        .insert(id, d3d9::surface(w, h, format, 0, 1, 0));
    id
}

/// The surface's first `n` bytes of row 0 and of row 1.
fn rows(ctx: &mut Context, surf: u32, n: usize) -> [Vec<u8>; 2] {
    assert_eq!(
        IDirect3DSurface9::LockRect(ctx, surf, LOCKED, 0, 0x10),
        S_OK
    );
    let [pitch, bits]: [u32; 2] = ctx.memory.read(LOCKED);
    let row = |ctx: &Context, y: u32| {
        crate::guest::bytes(&ctx.memory, bits.wrapping_add(y.wrapping_mul(pitch)), n)
            .map(<[u8]>::to_vec)
            .unwrap_or_default()
    };
    let out = [row(ctx, 0), row(ctx, 1)];
    IDirect3DSurface9::UnlockRect(ctx, surf);
    out
}

fn load(ctx: &mut Context, surf: u32, ck: u32) -> u32 {
    assert!(crate::guest::write_bytes(
        &mut ctx.memory,
        SRC,
        &[1, 2, 3, 4]
    ));
    ctx.memory.write(RECT, [0i32, 0, 2, 2]);
    D3DXLoadSurfaceFromMemory(ctx, surf, 0, 0, SRC, D3DFMT_P8, 2, 0, RECT, NONE, ck)
}

/// Wine: dlls/d3dx9_36/d3dx_helpers.c d3dx_load_pixels_from_pixels (lines 3227-3243): a source
/// and destination of the same format and size with no colour key and no conversion flags are
/// copied without looking at any palette. D3DX_FILTER_NONE and a NULL source palette are D3D_OK
/// and the bytes arrive.
#[test]
fn p8_without_palette_is_copied() {
    in_own_process(
        concat!(module_path!(), "::p8_without_palette_is_copied"),
        || {
            let mut ctx = setup();
            let dst = surface(0x9000_0001, 2, 2, D3DFMT_P8);
            assert_eq!(load(&mut ctx, dst, 0), S_OK);
            assert_eq!(rows(&mut ctx, dst, 2), [vec![1, 2], vec![3, 4]]);
        },
    );
}

/// A conversion to another colour format needs the palette (Wine reads it and faults on NULL): still
/// refused here. A P8 destination that needs a conversion (a colour key) is E_NOTIMPL, as no P8
/// conversion is supported, whatever the palette.
#[test]
fn p8_without_palette_is_not_converted() {
    in_own_process(
        concat!(module_path!(), "::p8_without_palette_is_not_converted"),
        || {
            let mut ctx = setup();
            let argb = surface(0x9000_0002, 2, 2, D3DFMT_A8R8G8B8);
            assert_eq!(load(&mut ctx, argb, 0), D3DERR_INVALIDCALL);
            let dst = surface(0x9000_0003, 2, 2, D3DFMT_P8);
            assert_eq!(load(&mut ctx, dst, 0x00ff_ffff), E_NOTIMPL);
        },
    );
}

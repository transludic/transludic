//! A flippable texture chain (DDSCAPS_COMPLEX | DDSCAPS_FLIP | DDSCAPS_TEXTURE with back
//! buffers) is created and flips like any other chain: Windows does (Wine's
//! dlls/ddraw/tests/ddraw1.c test_flip 5497-5500 and its ddraw2/4/7 twins, todo_wine there:
//! Wine's ddraw_surface_create refuses it). A mipmapped one stays refused, as Wine (faked!).
// provenance: wine-informed dlls/ddraw/tests/ddraw1.c test_flip

use super::*;
use crate::test_util::in_own_process;
use runtime::Context;

const OUT: u32 = 0x2010;
const CAPS: u32 = 0x2020;
const DESC: u32 = 0x2100;
const LOCK: u32 = 0x2200;

const COMPLEX: u32 = 0x8;
const FLIP: u32 = 0x10;
const BACKBUFFER: u32 = 0x4;
const FRONTBUFFER: u32 = 0x20;
const TEXTURE: u32 = 0x1000;
const MIPMAP: u32 = 0x40_0000;

fn create(ctx: &mut Context, dd: u32, caps: u32) -> DD {
    ctx.memory[DESC..][..108].fill(0);
    // dwSize; DDSD_CAPS | HEIGHT | WIDTH | BACKBUFFERCOUNT; 64x64 (test_flip has 512x512;
    // the test heap is 1 MB); three back buffers.
    ctx.memory
        .write::<[u32; 6]>(DESC, [108, 0x1 | 0x2 | 0x4 | 0x20, 64, 64, 0, 3]);
    ctx.memory.write::<u32>(DESC + 104, caps);
    IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0)
}

fn caps_of(ctx: &mut Context, s: u32) -> u32 {
    assert_eq!(IDirectDrawSurface::GetCaps(ctx, s, CAPS), DD::OK);
    ctx.memory.read::<u32>(CAPS)
}

fn next(ctx: &mut Context, s: u32) -> u32 {
    ctx.memory.write::<u32>(CAPS, FLIP);
    assert_eq!(
        IDirectDrawSurface::GetAttachedSurface(ctx, s, CAPS, OUT),
        DD::OK
    );
    let n = ctx.memory.read::<u32>(OUT);
    IDirectDrawSurface::Release(ctx, n);
    n
}

/// The first pixel dword of `s`, after writing `put` there when given.
fn pixel(ctx: &mut Context, s: u32, put: Option<u32>) -> u32 {
    ctx.memory[LOCK..][..108].fill(0);
    ctx.memory.write::<u32>(LOCK, 108);
    assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, LOCK, 1, 0), DD::OK); // DDLOCK_WAIT
    let bits = ctx.memory.read::<u32>(LOCK + 36);
    if let Some(v) = put {
        ctx.memory.write::<u32>(bits, v);
    }
    let v = ctx.memory.read::<u32>(bits);
    assert_eq!(IDirectDrawSurface::Unlock(ctx, s, 0), DD::OK);
    v
}

#[test]
fn a_flippable_texture_chain_is_made_and_flips() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_flippable_texture_chain_is_made_and_flips"
        ),
        || {
            let (mut ctx, w) = super::tests_lost_device::setup("ddraw");
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDraw::SetCooperativeLevel(ctx, dd, w, 0x10 | 0x1),
                DD::OK
            );
            // Mipmapped: refused, as Wine.
            assert_eq!(
                create(ctx, dd, COMPLEX | FLIP | TEXTURE | MIPMAP),
                DD::ERR_INVALIDCAPS
            );
            assert_eq!(create(ctx, dd, COMPLEX | FLIP | TEXTURE), DD::OK);
            let front = ctx.memory.read::<u32>(OUT);
            let base = COMPLEX | FLIP | TEXTURE;
            let mask = base | FRONTBUFFER | BACKBUFFER;
            assert_eq!(caps_of(ctx, front) & mask, base | FRONTBUFFER);
            let b1 = next(ctx, front);
            let b2 = next(ctx, b1);
            let b3 = next(ctx, b2);
            assert_eq!(next(ctx, b3), front);
            assert_eq!(caps_of(ctx, b1) & mask, base | BACKBUFFER);
            assert_eq!(caps_of(ctx, b2) & mask, base);
            // test_flip's rotation: b1 red, b2 green, b3 blue; a Flip moves each one forward.
            pixel(ctx, b1, Some(0xff_0000));
            pixel(ctx, b2, Some(0x00_ff00));
            pixel(ctx, b3, Some(0x00_00ff));
            assert_eq!(IDirectDrawSurface::Flip(ctx, front, 0, 1), DD::OK);
            assert_eq!(pixel(ctx, b1, None), 0x00_ff00);
            assert_eq!(pixel(ctx, b2, None), 0x00_00ff);
            assert_eq!(pixel(ctx, front, None), 0xff_0000);
        },
    );
}

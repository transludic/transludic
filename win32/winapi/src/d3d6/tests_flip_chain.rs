//! Flipping chains as Wine's test_flip has them (dlls/ddraw/tests/ddraw1.c:5476-5560): the caps
//! CreateSurface refuses, a chain of three back buffers in a ring GetAttachedSurface walks, the
//! caps and back buffer count of each, and the flips Flip refuses. A crash in ddraw1's run
//! (it called through the NULL a missing second back buffer left) ended the file there.
// provenance: wine-informed dlls/ddraw/tests/ddraw1.c test_flip

use super::*;
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2000;
const CAPS: u32 = 0x2100;
const OUT: u32 = 0x2110;
/// test_flip's placement: the memory caps it leaves out of each comparison.
const PLACEMENT: u32 = DDSCAPS_LOCALVIDMEM | DDSCAPS_VIDEOMEMORY | DDSCAPS_SYSTEMMEMORY;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x80_0000);
    unsafe { IDirectDrawSurface4::VTABLE = 0x8300 };
    ctx
}

/// CreateSurface from a DDSURFACEDESC: DDSD_CAPS (and the size unless it's a primary), the
/// back buffer count when `count` is Some.
fn create(ctx: &mut Context, caps: u32, count: Option<u32>) -> Result<u32, u32> {
    ctx.memory[DESC..][..108].fill(0);
    let mut flags = DDSD_CAPS;
    if caps & DDSCAPS_PRIMARYSURFACE == 0 {
        flags |= DDSD_WIDTH | DDSD_HEIGHT;
    }
    if let Some(n) = count {
        flags |= DDSD_BACKBUFFERCOUNT;
        ctx.memory.write::<u32>(DESC + 20, n);
    }
    ctx.memory.write::<[u32; 4]>(DESC, [108, flags, 512, 512]);
    ctx.memory.write::<u32>(DESC + 104, caps);
    create_surface(ctx, DESC)
}

/// The surface's caps (less the placement) and back buffer count, by GetSurfaceDesc.
fn caps_and_count(ctx: &mut Context, s: u32) -> (u32, u32) {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<u32>(DESC, 108);
    fill_desc(ctx, s, DESC, 0, 0);
    (
        ctx.memory.read::<u32>(DESC + 104) & !PLACEMENT,
        ctx.memory.read::<u32>(DESC + 20),
    )
}

/// The d3d9 object holding the surface's pixels.
fn obj(s: u32) -> u32 {
    surf(s).map_or(0, |x| x.obj)
}

/// GetAttachedSurface(DDSCAPS_FLIP).
fn next(ctx: &mut Context, s: u32) -> u32 {
    ctx.memory.write::<u32>(CAPS, DDSCAPS_FLIP);
    assert_eq!(
        IDirectDrawSurface4::GetAttachedSurface(ctx, s, CAPS, OUT),
        DD_OK
    );
    ctx.memory.read::<u32>(OUT)
}

fn flip_chain_as_wine(kind: u32) {
    let mut ctx = setup();
    let ctx = &mut ctx;
    let base = DDSCAPS_COMPLEX | DDSCAPS_FLIP | kind;
    // ddraw1.c:5484-5497: no back buffer count, a count without DDSCAPS_FLIP, DDSCAPS_FLIP
    // without DDSCAPS_COMPLEX.
    assert_eq!(create(ctx, base, None), Err(DDERR_INVALIDCAPS));
    assert_eq!(
        create(ctx, base & !DDSCAPS_FLIP, Some(3)),
        Err(DDERR_INVALIDCAPS)
    );
    assert_eq!(
        create(ctx, base & !DDSCAPS_COMPLEX, Some(3)),
        Err(DDERR_INVALIDCAPS)
    );
    let front = create(ctx, base, Some(3)).expect("a flipping chain");

    // ddraw1.c:5520-5544: the front, three back buffers (the first one DDSCAPS_BACKBUFFER), and
    // back to the front.
    let mut expected = DDSCAPS_FRONTBUFFER | base;
    if kind & DDSCAPS_PRIMARYSURFACE != 0 {
        expected |= DDSCAPS_VISIBLE;
    }
    assert_eq!(caps_and_count(ctx, front), (expected, 3));
    let b1 = next(ctx, front);
    expected &= !(DDSCAPS_VISIBLE | DDSCAPS_PRIMARYSURFACE | DDSCAPS_FRONTBUFFER);
    assert_eq!(caps_and_count(ctx, b1), (expected | DDSCAPS_BACKBUFFER, 0));
    let b2 = next(ctx, b1);
    assert_eq!(caps_and_count(ctx, b2), (expected, 0));
    let b3 = next(ctx, b2);
    assert_eq!(caps_and_count(ctx, b3), (expected, 0));
    assert_eq!(next(ctx, b3), front);
    assert_eq!(flip_chain(front), vec![b1, b2, b3]);

    // ddraw1.c:5552-5565: a surface not in the chain, the front itself, and a back buffer are
    // no flips.
    let other = create(ctx, DDSCAPS_OFFSCREENPLAIN, None).expect("an offscreen surface");
    assert_eq!(
        IDirectDrawSurface4::Flip(ctx, front, other, 0),
        DDERR_NOTFLIPPABLE
    );
    assert_eq!(
        IDirectDrawSurface4::Flip(ctx, front, front, 0),
        DDERR_NOTFLIPPABLE
    );
    for b in [b1, b2, b3] {
        assert_eq!(IDirectDrawSurface4::Flip(ctx, b, 0, 0), DDERR_NOTFLIPPABLE);
    }
    assert_eq!(IDirectDrawSurface4::Flip(ctx, front, b2, 0), DD_OK);

    // The chain is one object: its references count on the front (four GetAttachedSurface
    // calls added theirs), and its last release frees every buffer.
    for _ in 0..4 {
        surface_release(ctx, front);
    }
    assert_eq!(surface_release(ctx, front), 0);
    for s in [front, b1, b2, b3] {
        assert!(surf(s).is_none(), "{s:#x} freed with its chain");
    }
}

#[test]
fn primary_flip_chain_as_wine() {
    in_own_process(
        concat!(module_path!(), "::primary_flip_chain_as_wine"),
        || flip_chain_as_wine(DDSCAPS_PRIMARYSURFACE),
    );
}

#[test]
fn offscreen_flip_chain_as_wine() {
    in_own_process(
        concat!(module_path!(), "::offscreen_flip_chain_as_wine"),
        || flip_chain_as_wine(DDSCAPS_OFFSCREENPLAIN),
    );
}

/// A flippable texture is made, as Windows makes one (ddraw1.c:5498-5500's todo_wine_if: Wine
/// refuses it), but not a flippable mipmapped one (Wine's refusal: no Windows result says
/// otherwise); a primary with DDSCAPS_COMPLEX but no DDSCAPS_FLIP, a texture primary,
/// DDSCAPS_COMPLEX without DDSCAPS_FLIP or DDSCAPS_MIPMAP, and DDSD_MIPMAPCOUNT without
/// DDSCAPS_COMPLEX are refused (Wine: dlls/ddraw/surface.c ddraw_surface_create).
#[test]
fn flip_caps_refused_as_wine() {
    in_own_process(
        concat!(module_path!(), "::flip_caps_refused_as_wine"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let tex = DDSCAPS_COMPLEX | DDSCAPS_FLIP | DDSCAPS_TEXTURE;
            let front = create(ctx, tex, Some(3)).expect("a flippable texture");
            assert_eq!(flip_chain(front).len(), 3);
            let primary = DDSCAPS_PRIMARYSURFACE | DDSCAPS_COMPLEX;
            assert_eq!(create(ctx, primary, None), Err(DDERR_INVALIDCAPS));
            assert_eq!(
                create(ctx, tex | DDSCAPS_MIPMAP, Some(1)),
                Err(DDERR_INVALIDCAPS)
            );
            let texture_primary = DDSCAPS_PRIMARYSURFACE | DDSCAPS_TEXTURE;
            assert_eq!(create(ctx, texture_primary, None), Err(DDERR_INVALIDCAPS));
            let complex = DDSCAPS_COMPLEX | DDSCAPS_TEXTURE;
            assert_eq!(create(ctx, complex, None), Err(DDERR_INVALIDCAPS));
            // DDSD_MIPMAPCOUNT on a mipmapped texture without DDSCAPS_COMPLEX.
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<[u32; 4]>(
                DESC,
                [
                    108,
                    DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT | DDSD_MIPMAPCOUNT,
                    64,
                    64,
                ],
            );
            ctx.memory.write::<u32>(DESC + 24, 2);
            ctx.memory
                .write::<u32>(DESC + 104, DDSCAPS_TEXTURE | DDSCAPS_MIPMAP);
            assert_eq!(create_surface(ctx, DESC), Err(DDERR_INVALIDCAPS));
        },
    );
}

/// The chain Thief asks for (caps COMPLEX | FLIP | PRIMARYSURFACE | VIDEOMEMORY, one back
/// buffer): made as before, the back buffer the first attached surface. Flip moves the back
/// buffer's pixels to the front and shows the front.
#[test]
fn one_back_buffer_chain_as_thief_asks() {
    in_own_process(
        concat!(module_path!(), "::one_back_buffer_chain_as_thief_asks"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let front = create(ctx, 0x4218, Some(1)).expect("Thief's primary");
            let back = next(ctx, front);
            assert_eq!(
                surf(front).map(|s| s.attached.first().copied()),
                Some(Some(back))
            );
            assert_eq!(next(ctx, back), front);
            assert_eq!(caps_and_count(ctx, front).1, 1);
            let (o_front, o_back) = (obj(front), obj(back));
            assert_eq!(IDirectDrawSurface4::Flip(ctx, front, 0, 0), DD_OK);
            assert_eq!(lock().shown, front);
            assert_eq!((obj(front), obj(back)), (o_back, o_front));
        },
    );
}

//! Flip chains built by hand with AddAttachedSurface (IDirectDraw surfaces): the caps the
//! attach gives both ends and the detach takes back.
// Expected values: Wine's dlls/ddraw/tests/ddraw1.c test_surface_attachment (the
// check_surface_caps rows around the primary, the offscreen plain surface and the
// BACKBUFFER/FRONTBUFFER pair).
// The GetAttachedSurface rows and those on a complex primary's own back buffers are left out.
// What the last Release and the pairing rule do comes from Wine's code (surface.c
// ddraw_surface_cleanup, ddraw_surface4_AddAttachedSurface), which no test row checks.

use super::*;
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2000;
const OUT: u32 = 0x2100;
/// The memory placement bits (Wine's check_surface_caps takes them as `placement`).
const PLACEMENT: u32 = DDSCAPS_VIDEOMEMORY | DDSCAPS_LOCALVIDMEM | DDSCAPS_SYSTEMMEMORY;

/// IDirectDraw::CreateSurface with a DDSURFACEDESC (108 bytes): a version 1 surface.
fn surface1(ctx: &mut Context, flags: u32, caps: u32, w: u32, h: u32) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<[u32; 4]>(DESC, [108, flags, h, w]);
    ctx.memory.write::<u32>(DESC + 104, caps);
    assert_eq!(IDirectDraw::CreateSurface(ctx, 0, DESC, OUT, 0), DD_OK);
    ctx.memory.read::<u32>(OUT)
}

fn caps(s: u32) -> u32 {
    surf(s).map_or(0, |x| x.caps) & !PLACEMENT
}

fn refs(s: u32) -> u32 {
    surf(s).map_or(0, |x| x.refs)
}

const WH: u32 = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT;

fn add(ctx: &mut Context, a: u32, b: u32) -> u32 {
    IDirectDrawSurface4::AddAttachedSurface(ctx, a, b)
}

fn del(ctx: &mut Context, a: u32, b: u32) -> u32 {
    IDirectDrawSurface4::DeleteAttachedSurface(ctx, a, 0, b)
}

/// A context with DirectDraw at the exclusive level (the level Wine's test attaches at).
fn setup() -> Context {
    let mut ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
    unsafe {
        IDirectDrawSurface4::VTABLE = 0x8300;
    }
    // DDSCL_EXCLUSIVE | DDSCL_FULLSCREEN
    assert_eq!(
        IDirectDraw::SetCooperativeLevel(&mut ctx, 0, 0, 0x11),
        DD_OK
    );
    ctx
}

/// The primary, and its size.
fn primary(ctx: &mut Context) -> (u32, u32, u32) {
    let s1 = surface1(ctx, DDSD_CAPS, DDSCAPS_PRIMARYSURFACE, 0, 0);
    let (w, h) = surf(s1).map_or((0, 0), |x| (x.width, x.height));
    (s1, w, h)
}

#[test]
fn hand_built_flip_chain_caps() {
    in_own_process(
        concat!(module_path!(), "::hand_built_flip_chain_caps"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (s1, w, h) = primary(ctx);
            let s2 = surface1(ctx, WH, DDSCAPS_OFFSCREENPLAIN, w, h);
            let s3 = surface1(ctx, WH, DDSCAPS_OFFSCREENPLAIN, w, h);
            let s4 = surface1(ctx, WH, DDSCAPS_OFFSCREENPLAIN, 128, 128);
            let s5 = surface1(ctx, WH, DDSCAPS_BACKBUFFER, w, h);
            let s6 = surface1(ctx, WH, DDSCAPS_FRONTBUFFER, w, h);

            assert_eq!(caps(s1), DDSCAPS_PRIMARYSURFACE | DDSCAPS_VISIBLE);
            assert_eq!(add(ctx, s1, s2), DD_OK);
            assert_eq!(
                caps(s1),
                DDSCAPS_PRIMARYSURFACE | DDSCAPS_FRONTBUFFER | DDSCAPS_VISIBLE | DDSCAPS_FLIP
            );
            // The reverse without detaching first; and the same pair again.
            assert_eq!(add(ctx, s2, s1), DDERR_SURFACEALREADYATTACHED);
            assert_eq!(add(ctx, s1, s2), DDERR_SURFACEALREADYATTACHED);
            assert_eq!(del(ctx, s1, s2), DD_OK);
            assert_eq!(caps(s1), DDSCAPS_PRIMARYSURFACE | DDSCAPS_VISIBLE);

            assert_eq!(add(ctx, s2, s1), DD_OK);
            // Detaching reversed.
            assert_eq!(del(ctx, s1, s2), DDERR_CANNOTDETACHSURFACE);
            assert_eq!(del(ctx, s2, s1), DD_OK);

            assert_eq!(add(ctx, s2, s3), DD_OK);
            assert_eq!(del(ctx, s2, s3), DD_OK);

            assert_eq!(add(ctx, s1, s4), DDERR_CANNOTATTACHSURFACE);
            assert_eq!(add(ctx, s4, s1), DDERR_CANNOTATTACHSURFACE);

            assert_eq!(caps(s5), DDSCAPS_BACKBUFFER);
            assert_eq!(caps(s6), DDSCAPS_FRONTBUFFER);
            assert_eq!(add(ctx, s5, s6), DD_OK);
            assert_eq!(caps(s5), DDSCAPS_FLIP | DDSCAPS_BACKBUFFER);
            assert_eq!(caps(s6), DDSCAPS_FLIP | DDSCAPS_FRONTBUFFER);
            assert_eq!(add(ctx, s1, s6), DDERR_CANNOTATTACHSURFACE);
            assert_eq!(add(ctx, s1, s5), DDERR_CANNOTATTACHSURFACE);
            assert_eq!(del(ctx, s5, s6), DD_OK);
            assert_eq!(caps(s5), DDSCAPS_BACKBUFFER);
            assert_eq!(caps(s6), 0);
            assert_eq!(caps(s1), DDSCAPS_VISIBLE | DDSCAPS_PRIMARYSURFACE);
            assert_eq!(add(ctx, s1, s5), DD_OK);
            assert_eq!(
                caps(s1),
                DDSCAPS_FLIP | DDSCAPS_FRONTBUFFER | DDSCAPS_VISIBLE | DDSCAPS_PRIMARYSURFACE
            );
            assert_eq!(caps(s5), DDSCAPS_FLIP | DDSCAPS_BACKBUFFER);
            assert_eq!(caps(s6), 0);
            assert_eq!(add(ctx, s5, s6), DD_OK);
            assert_eq!(
                caps(s1),
                DDSCAPS_VISIBLE | DDSCAPS_PRIMARYSURFACE | DDSCAPS_FRONTBUFFER | DDSCAPS_FLIP
            );
            assert_eq!(caps(s5), DDSCAPS_FLIP | DDSCAPS_BACKBUFFER);
            assert_eq!(caps(s6), DDSCAPS_FLIP);

            assert_eq!(del(ctx, s1, s6), DDERR_SURFACENOTATTACHED);
            assert_eq!(del(ctx, s6, s1), DDERR_CANNOTDETACHSURFACE);
            assert_eq!((refs(s5), refs(s6)), (2, 2));
            // The chain's first member leaves: the next takes its place.
            assert_eq!(del(ctx, s1, s5), DD_OK);
            assert_eq!((refs(s5), refs(s6)), (1, 2));
            assert_eq!(
                caps(s1),
                DDSCAPS_VISIBLE | DDSCAPS_PRIMARYSURFACE | DDSCAPS_FRONTBUFFER | DDSCAPS_FLIP
            );
            assert_eq!(caps(s5), DDSCAPS_BACKBUFFER);
            assert_eq!(caps(s6), DDSCAPS_FLIP | DDSCAPS_BACKBUFFER);
            assert_eq!(del(ctx, s5, s6), DDERR_SURFACENOTATTACHED);
            assert_eq!(refs(s6), 2);
            assert_eq!(del(ctx, s1, s6), DD_OK);
            assert_eq!(caps(s6), 0);
            assert_eq!(surface_release(ctx, s1), 0);
            assert_eq!(caps(s6), 0);
            assert_eq!(surface_release(ctx, s6), 0);
            assert_eq!(surface_release(ctx, s5), 0);
        },
    );
}

/// Wine: surface.c ddraw_surface_cleanup: the last Release of a chain's first surface detaches
/// its members, which get their caps back and can be attached again.
#[test]
fn release_of_chain_front_frees_its_members() {
    in_own_process(
        concat!(module_path!(), "::release_of_chain_front_frees_its_members"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (s1, w, h) = primary(ctx);
            let s2 = surface1(ctx, WH, DDSCAPS_OFFSCREENPLAIN, w, h);
            let s3 = surface1(ctx, WH, DDSCAPS_OFFSCREENPLAIN, w, h);
            assert_eq!(add(ctx, s1, s2), DD_OK);
            assert_eq!(refs(s2), 2);
            assert_eq!(surface_release(ctx, s1), 0);
            assert_eq!(refs(s2), 1);
            assert_eq!(caps(s2), DDSCAPS_OFFSCREENPLAIN);
            assert_eq!(add(ctx, s3, s2), DD_OK);
            assert_eq!(
                caps(s2),
                DDSCAPS_OFFSCREENPLAIN | DDSCAPS_FLIP | DDSCAPS_BACKBUFFER
            );
        },
    );
}

/// Wine: surface.c ddraw_surface4_AddAttachedSurface: a surface that could join a flip chain
/// attaches only to a same-sized primary or offscreen plain surface, or to a version 1 surface
/// that isn't a Z buffer, texture or overlay; a primary needs the exclusive level.
#[test]
fn flip_attach_pairing_and_level() {
    in_own_process(
        concat!(module_path!(), "::flip_attach_pairing_and_level"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (s1, w, h) = primary(ctx);
            let s2 = surface1(ctx, WH, DDSCAPS_OFFSCREENPLAIN, w, h);
            let tex = surface1(ctx, WH, DDSCAPS_TEXTURE, w, h);
            assert_eq!(add(ctx, tex, s2), DDERR_CANNOTATTACHSURFACE);
            assert_eq!(caps(tex) & DDSCAPS_FLIP, 0);
            // An IDirectDraw4 3D device surface: not version 1, and not a primary/offscreen pair.
            ctx.memory[0x2000..][..124].fill(0);
            ctx.memory.write::<[u32; 4]>(0x2000, [124, WH, h, w]);
            ctx.memory.write::<u32>(0x2000 + 104, DDSCAPS_3DDEVICE);
            let dev = create_surface(ctx, 0x2000).expect("CreateSurface");
            assert_eq!(add(ctx, dev, s2), DDERR_CANNOTATTACHSURFACE);
            assert_eq!(caps(dev) & DDSCAPS_FLIP, 0);
            // DDSCL_NORMAL
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, 0, 0, 8), DD_OK);
            assert_eq!(add(ctx, s1, s2), DDERR_NOEXCLUSIVEMODE);
        },
    );
}

//! Flip chains built by hand with AddAttachedSurface (IDirectDraw surfaces): the caps the
//! attach gives both ends and the detach takes back.
// Expected values: Wine's dlls/ddraw/tests/ddraw1.c test_surface_attachment (the
// check_surface_caps rows around the primary, the offscreen plain surface and the
// BACKBUFFER/FRONTBUFFER pair).
// The hr rows we don't model (DDERR_SURFACEALREADYATTACHED on the reverse attach,
// DDERR_CANNOTDETACHSURFACE on the reversed detach) are left out.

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

#[test]
fn hand_built_flip_chain_caps() {
    in_own_process(
        concat!(module_path!(), "::hand_built_flip_chain_caps"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
            unsafe {
                IDirectDrawSurface4::VTABLE = 0x8300;
            }
            let ctx = &mut ctx;
            const WH: u32 = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT;
            let s1 = surface1(ctx, DDSD_CAPS, DDSCAPS_PRIMARYSURFACE, 0, 0);
            let (w, h) = surf(s1).map_or((0, 0), |x| (x.width, x.height));
            let s2 = surface1(ctx, WH, DDSCAPS_OFFSCREENPLAIN, w, h);
            let s5 = surface1(ctx, WH, DDSCAPS_BACKBUFFER, w, h);
            let s6 = surface1(ctx, WH, DDSCAPS_FRONTBUFFER, w, h);
            let add = |ctx: &mut Context, a, b| IDirectDrawSurface4::AddAttachedSurface(ctx, a, b);
            let del =
                |ctx: &mut Context, a, b| IDirectDrawSurface4::DeleteAttachedSurface(ctx, a, 0, b);

            assert_eq!(caps(s1), DDSCAPS_PRIMARYSURFACE | DDSCAPS_VISIBLE);
            assert_eq!(add(ctx, s1, s2), DD_OK);
            assert_eq!(
                caps(s1),
                DDSCAPS_PRIMARYSURFACE | DDSCAPS_FRONTBUFFER | DDSCAPS_VISIBLE | DDSCAPS_FLIP
            );
            assert_eq!(del(ctx, s1, s2), DD_OK);
            assert_eq!(caps(s1), DDSCAPS_PRIMARYSURFACE | DDSCAPS_VISIBLE);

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
        },
    );
}

//! AddAttachedSurface of IDirectDraw (version 1) surfaces: the attach succeeds (DD_OK, as Wine
//! and main), and the flip-chain caps Wine sets on such a pair are logged as missing (issue
//! 1226), a soft "differs" site.
// Expected values: Wine's dlls/ddraw/tests/ddraw1.c test_surface_attachment (the primary and a
// same-sized offscreen plain surface attach: DD_OK), and surface.c ddraw_surface_attach_surface
// (a surface attached to itself: DDERR_CANNOTATTACHSURFACE).

use super::*;
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2000;
const OUT: u32 = 0x2100;
const WH: u32 = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT;

/// IDirectDraw::CreateSurface with a DDSURFACEDESC (108 bytes): a version 1 surface.
fn surface1(ctx: &mut Context, flags: u32, caps: u32, w: u32, h: u32) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<[u32; 4]>(DESC, [108, flags, h, w]);
    ctx.memory.write::<u32>(DESC + 104, caps);
    assert_eq!(IDirectDraw::CreateSurface(ctx, 0, DESC, OUT, 0), DD_OK);
    ctx.memory.read::<u32>(OUT)
}

fn site() -> Option<(&'static str, u64)> {
    crate::faked::snapshot()
        .into_iter()
        .find(|(_, area, what, _)| *area == "d3d6" && what.contains("(issue 1226)"))
        .map(|(kind, _, _, n)| (kind, n))
}

#[test]
fn v1_attach_succeeds_and_logs_missing_flip_caps() {
    in_own_process(
        concat!(
            module_path!(),
            "::v1_attach_succeeds_and_logs_missing_flip_caps"
        ),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
            unsafe {
                IDirectDrawSurface4::VTABLE = 0x8300;
            }
            let ctx = &mut ctx;
            // DDSCL_EXCLUSIVE | DDSCL_FULLSCREEN, the level Wine's test attaches at.
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, 0, 0, 0x11), DD_OK);
            let p = surface1(ctx, DDSD_CAPS, DDSCAPS_PRIMARYSURFACE, 0, 0);
            let (w, h) = surf(p).map_or((0, 0), |x| (x.width, x.height));
            let o = surface1(ctx, WH, DDSCAPS_OFFSCREENPLAIN, w, h);
            let t = surface1(ctx, WH, DDSCAPS_TEXTURE, w, h);
            let refs = |s: u32| surf(s).map_or(0, |x| x.refs);

            // A surface attached to itself: refused.
            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(ctx, p, p),
                DDERR_CANNOTATTACHSURFACE
            );
            // A texture can't join a flip chain: attached, nothing logged.
            assert_eq!(IDirectDrawSurface4::AddAttachedSurface(ctx, p, t), DD_OK);
            assert_eq!(site(), None);

            let before = refs(o);
            assert_eq!(IDirectDrawSurface4::AddAttachedSurface(ctx, p, o), DD_OK);
            assert!(surf(p).is_some_and(|x| x.attached.contains(&o)));
            assert_eq!(refs(o), before + 1, "the attachment holds a reference");
            assert_eq!(site(), Some(("differs", 1)), "a soft site, logged");
            assert_eq!(
                IDirectDrawSurface4::DeleteAttachedSurface(ctx, p, 0, o),
                DD_OK
            );
            assert_eq!(refs(o), before);
        },
    );
}

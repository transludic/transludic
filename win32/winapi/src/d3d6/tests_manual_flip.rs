//! Manual flipping chains via AddAttachedSurface / DeleteAttachedSurface in d3d6.

use super::*;
use crate::test_util::{context, in_own_process};

const DESC: u32 = 0x2000;
const OUT: u32 = 0x2100;
const CAPS: u32 = 0x2120;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x20000);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDraw4::VTABLE = 0x8104;
        IDirectDrawSurface4::VTABLE = 0x8108;
    }
    ctx
}

fn make_v1_plain(ctx: &mut Context, dd1: u32, w: u32, h: u32) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<u32>(DESC, 108);
    ctx.memory
        .write::<u32>(DESC + 4, DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT);
    ctx.memory.write::<u32>(DESC + 8, h);
    ctx.memory.write::<u32>(DESC + 12, w);
    ctx.memory.write::<u32>(DESC + 104, DDSCAPS_OFFSCREENPLAIN);
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd1, DESC, OUT, 0), DD_OK);
    ctx.memory.read::<u32>(OUT)
}

#[test]
fn manual_flip_chain_three_surfaces_and_errors() {
    in_own_process(
        concat!(
            module_path!(),
            "::manual_flip_chain_three_surfaces_and_errors"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD_OK);
            let dd1 = ctx.memory.read::<u32>(OUT);

            let s1 = make_v1_plain(ctx, dd1, 32, 32);
            let s2 = make_v1_plain(ctx, dd1, 32, 32);
            let s3 = make_v1_plain(ctx, dd1, 32, 32);
            let s_diff = make_v1_plain(ctx, dd1, 16, 16);

            // Size mismatch is rejected.
            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(ctx, s1, s_diff),
                DDERR_CANNOTATTACHSURFACE
            );

            // Attach s2 to s1 -> 2-surface ring s1 (front) -> s2 (back) -> s1.
            assert_eq!(IDirectDrawSurface4::AddAttachedSurface(ctx, s1, s2), DD_OK);
            assert_eq!(surf(s2).map(|x| x.refs), Some(2));
            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(ctx, s1, s2),
                DDERR_SURFACEALREADYATTACHED
            );

            // Cannot detach the flip chain start (s1) from s2.
            assert_eq!(
                IDirectDrawSurface4::DeleteAttachedSurface(ctx, s2, 0, s1),
                DDERR_CANNOTDETACHSURFACE
            );
            // Unattached surface -> DDERR_SURFACENOTATTACHED.
            assert_eq!(
                IDirectDrawSurface4::DeleteAttachedSurface(ctx, s1, 0, s3),
                DDERR_SURFACENOTATTACHED
            );

            // Attach s3 after s2 -> 3-surface ring s1 -> s2 -> s3 -> s1.
            assert_eq!(IDirectDrawSurface4::AddAttachedSurface(ctx, s2, s3), DD_OK);
            assert_eq!(flip_chain(s1), vec![s2, s3]);
            assert!(chain_of(s3).is_some_and(|(f, _)| f == s1));

            // GetAttachedSurface finds next surface in the ring.
            ctx.memory.write::<u32>(CAPS, DDSCAPS_FLIP);
            assert_eq!(
                IDirectDrawSurface4::GetAttachedSurface(ctx, s1, CAPS, OUT),
                DD_OK
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), s2);
            IDirectDrawSurface4::Release(ctx, s2);

            // Flip rotates the 3 objects around the ring.
            let objs_before = [s1, s2, s3].map(|s| surf(s).unwrap().obj);
            assert_eq!(IDirectDrawSurface4::Flip(ctx, s1, 0, 0), DD_OK);
            let objs_after = [s1, s2, s3].map(|s| surf(s).unwrap().obj);
            assert_eq!(objs_after, [objs_before[1], objs_before[2], objs_before[0]]);

            // Detach s3 from s2, then s2 from s1; refcounts return to 1 and release cleanly.
            assert_eq!(
                IDirectDrawSurface4::DeleteAttachedSurface(ctx, s2, 0, s3),
                DD_OK
            );
            assert_eq!(surf(s3).map(|x| x.refs), Some(1));
            assert_eq!(flip_chain(s1), vec![s2]);
            assert_eq!(
                IDirectDrawSurface4::DeleteAttachedSurface(ctx, s1, 0, s2),
                DD_OK
            );
            assert_eq!(surf(s2).map(|x| x.refs), Some(1));
            assert_eq!(IDirectDrawSurface4::Release(ctx, s3), 0);
            assert_eq!(IDirectDrawSurface4::Release(ctx, s2), 0);
            assert_eq!(IDirectDrawSurface4::Release(ctx, s1), 0);
            assert_eq!(IDirectDrawSurface4::Release(ctx, s_diff), 0);
        },
    );
}

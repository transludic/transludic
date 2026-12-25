//! IDirect3DDevice8::CopyRects copies non-lockable backbuffers and cross-pool surfaces without
//! triggering D3D9 lockability or StretchRect pool restrictions.

use super::edge_tests::{device, setup};
use super::*;
use crate::test_util::in_own_process;

const OUT: u32 = 0x5000;
const LOCKED: u32 = 0x5020;

#[test]
fn d3d8_copy_rects_bypasses_d3d9_lockable_and_pool_checks() {
    in_own_process(
        concat!(
            module_path!(),
            "::d3d8_copy_rects_bypasses_d3d9_lockable_and_pool_checks"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (_d3d, dev) = device(ctx);

            // Back buffer is created without D3DPRESENTFLAG_LOCKABLE_BACKBUFFER -> unlockable.
            assert_eq!(IDirect3DDevice8::GetBackBuffer(ctx, dev, 0, 0, OUT), S_OK);
            let bb = ctx.memory.read::<u32>(OUT);
            let (bw, bh, bf, unlockable) = {
                let st = d3d9::lock();
                let o = st.objects.get(&bb).unwrap();
                (o.width, o.height, o.format, o.unlockable)
            };
            assert!(unlockable);

            // Create a matching system-memory image surface.
            assert_eq!(
                IDirect3DDevice8::CreateImageSurface(ctx, dev, bw, bh, bf, OUT),
                S_OK
            );
            let sys = ctx.memory.read::<u32>(OUT);

            // Write known pixel into sysmem, CopyRects into backbuffer (GL-backed), then back.
            assert_eq!(IDirect3DSurface8::LockRect(ctx, sys, LOCKED, 0, 0), S_OK);
            let bits = ctx.memory.read::<u32>(LOCKED + 4);
            ctx.memory.write::<u32>(bits, 0x1122_3344);
            assert_eq!(IDirect3DSurface8::UnlockRect(ctx, sys), S_OK);

            // Non-lockable backbuffer -> sysmem must succeed.
            assert_eq!(
                IDirect3DDevice8::CopyRects(ctx, dev, bb, 0, 0, sys, 0),
                S_OK
            );
            // Sysmem -> GL-backed backbuffer must succeed.
            assert_eq!(
                IDirect3DDevice8::CopyRects(ctx, dev, sys, 0, 0, bb, 0),
                S_OK
            );
        },
    );
}

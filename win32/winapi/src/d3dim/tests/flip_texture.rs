//! A flippable texture chain's Flip rotates its surfaces and nothing else: Wine's
//! ddraw_surface1_Flip (dlls/ddraw/surface.c) updates the screen only for
//! DDSCAPS_PRIMARYSURFACE, so a FLIP | TEXTURE | 3DDEVICE chain Direct3D drew into stays off
//! screen. Its flips don't feed the audio mixer either (a program may flip those several times a
//! frame, in the middle of its work). A primary chain, the control, does both.
// provenance: wine-informed dlls/ddraw/surface.c ddraw_surface1_Flip

use super::*;
use crate::d3dim::bridge;
use std::sync::atomic::Ordering::Relaxed;

const PRIMARY: u32 = 0x200;
const COMPLEX: u32 = 0x8;
const FLIP: u32 = 0x10;

/// A COMPLEX | FLIP chain with one back buffer: `w`x`h` RGB565, or the primary's own size and
/// format when `caps` has PRIMARYSURFACE. Each surface gets guest pixels and a GPU render-target
/// copy, as if Direct3D had drawn into it. Returns the front buffer.
fn chain(ctx: &mut Context, dd: u32, caps: u32) -> u32 {
    fill(ctx, DESC, 108, 0);
    w32(ctx, DESC, 108);
    let mut flags = 0x1 | 0x20; // CAPS | BACKBUFFERCOUNT
    if caps & PRIMARY == 0 {
        flags |= 0x2 | 0x4 | 0x1000; // HEIGHT | WIDTH | PIXELFORMAT
        w32(ctx, DESC + 8, 64);
        w32(ctx, DESC + 12, 64);
        let pf = DESC + 72;
        w32(ctx, pf, 32);
        w32(ctx, pf + 4, 0x40); // DDPF_RGB
        w32(ctx, pf + 12, 16);
        w32(ctx, pf + 16, 0xf800);
        w32(ctx, pf + 20, 0x07e0);
        w32(ctx, pf + 24, 0x001f);
    }
    w32(ctx, DESC + 4, flags);
    w32(ctx, DESC + 20, 1);
    w32(ctx, DESC + 104, caps | COMPLEX | FLIP | DEVICE3D);
    assert_eq!(
        IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0) as u32,
        0,
        "{caps:#x}"
    );
    let front = r32(ctx, OUT);
    w32(ctx, MISC, FLIP);
    assert_eq!(
        IDirectDrawSurface::GetAttachedSurface(ctx, front, MISC, OUT) as u32,
        0
    );
    let back = r32(ctx, OUT);
    for s in [front, back] {
        fill(ctx, DESC, 108, 0);
        w32(ctx, DESC, 108);
        assert_eq!(IDirectDrawSurface::Lock(ctx, s, 0, DESC, 1, 0) as u32, 0);
        IDirectDrawSurface::Unlock(ctx, s, 0);
        assert!(bridge::ensure_mirror(ctx, s, bridge::Kind::RenderTarget).is_some());
    }
    front
}

fn counts() -> [u64; 3] {
    [
        bridge::GPU_PRESENTS.load(Relaxed),
        crate::ddraw::ddraw::PRESENTS.load(Relaxed),
        crate::ddraw::surface::FLIP_PUMPS.load(Relaxed),
    ]
}

#[test]
fn a_texture_chain_flip_is_not_shown_or_pumped() {
    in_own_process(
        concat!(
            module_path!(),
            "::a_texture_chain_flip_is_not_shown_or_pumped"
        ),
        || {
            let mut ctx = setup_sized(0x200_0000); // two 640x480 primary-sized surfaces
            let ctx = &mut ctx;
            DirectDrawCreate(ctx, 0, OUT, 0);
            let dd = r32(ctx, OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, 1, 0x11) as u32, 0);
            let tex = chain(ctx, dd, TEXTURE);
            let before = counts();
            assert_eq!(IDirectDrawSurface::Flip(ctx, tex, 0, 1) as u32, 0);
            assert_eq!(IDirectDrawSurface::Flip(ctx, tex, 0, 1) as u32, 0);
            assert_eq!(counts(), before, "[gpu presents, presents, pumps]");
            // The control: a primary chain's flip is shown (from the GPU copy) and pumped.
            let primary = chain(ctx, dd, PRIMARY);
            let before = counts();
            assert_eq!(IDirectDrawSurface::Flip(ctx, primary, 0, 1) as u32, 0);
            let after = counts();
            assert_eq!(after[0], before[0] + 1, "primary shown from the GPU copy");
            assert_eq!(after[2], before[2] + 1, "primary flip pumped");
        },
    );
}

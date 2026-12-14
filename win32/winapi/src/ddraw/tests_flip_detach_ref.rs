//! DeleteAttachedSurface of a member of a version-1 flip ring (three or more surfaces) gives the
//! surface after it in the ring an extra reference: Windows does (Wine's
//! dlls/ddraw/tests/ddraw1.c test_flip 5768-5778 and test_surface_attachment 6474-6478, 6504-6505,
//! todo_wine there: "when deleting a surface the next one in chain gets an extra reference").
//! In a two-surface ring the next one is the surface detached from, and it gets none
//! (test_flip 5699-5704).
// provenance: wine-informed dlls/ddraw/tests/ddraw1.c test_flip

use super::*;
use crate::test_util::in_own_process;
use runtime::Context;

const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100;

/// A DirectDraw object, exclusive and fullscreen on a test window (ddraw1.c test_flip and
/// test_surface_attachment's level).
fn exclusive() -> (Context, u32) {
    let (mut ctx, w) = super::tests_lost_device::setup("ddraw");
    let ctx_ = &mut ctx;
    assert_eq!(DirectDrawCreate(ctx_, 0, OUT, 0), DD::OK);
    let dd = ctx_.memory.read::<u32>(OUT);
    assert_eq!(
        IDirectDraw::SetCooperativeLevel(ctx_, dd, w, 0x10 | 0x1),
        DD::OK
    );
    (ctx, dd)
}

fn surface(ctx: &mut Context, dd: u32, caps: u32, size: Option<(u32, u32)>) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<u32>(DESC, 108);
    match size {
        Some((w, h)) => ctx
            .memory
            .write::<[u32; 3]>(DESC + 4, [0x1 | 0x2 | 0x4, h, w]),
        None => ctx.memory.write::<u32>(DESC + 4, 0x1),
    }
    ctx.memory.write::<u32>(DESC + 104, caps);
    assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
    ctx.memory.read::<u32>(OUT)
}

fn refcount(ctx: &mut Context, s: u32) -> u32 {
    IDirectDrawSurface::AddRef(ctx, s);
    IDirectDrawSurface::Release(ctx, s)
}

const PRIMARY: u32 = 0x200;
const FRONTBUFFER: u32 = 0x4000;
const BACKBUFFER: u32 = 0x4;
const DEVICE3D: u32 = 0x2000;

#[test]
fn detaching_from_a_three_surface_ring_adds_a_reference_to_the_next() {
    in_own_process(
        concat!(
            module_path!(),
            "::detaching_from_a_three_surface_ring_adds_a_reference_to_the_next"
        ),
        || {
            let (mut ctx, dd) = exclusive();
            let ctx = &mut ctx;
            // ddraw1.c test_flip 5636-5657.
            let front = surface(ctx, dd, PRIMARY | FRONTBUFFER, None);
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, front, DESC), DD::OK);
            let (h, w) = (
                ctx.memory.read::<u32>(DESC + 8),
                ctx.memory.read::<u32>(DESC + 12),
            );
            let back1 = surface(ctx, dd, BACKBUFFER | DEVICE3D, Some((w, h)));
            let back2 = surface(ctx, dd, FRONTBUFFER | DEVICE3D, Some((w, h)));

            // A two-surface ring (5687-5704): detaching gives no extra reference.
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, back1, back2),
                DD::OK
            );
            assert_eq!(refcount(ctx, back2), 2);
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, back1, 0, back2),
                DD::OK
            );
            assert_eq!(refcount(ctx, back2), 1);
            assert_eq!(refcount(ctx, back1), 1);

            // 5710-5740: front -> back1 -> back2 -> front.
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, front, back1),
                DD::OK
            );
            assert_eq!(refcount(ctx, back1), 2);
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, back1, back2),
                DD::OK
            );
            assert_eq!(refcount(ctx, back2), 2);

            // 5764-5778.
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, front, 0, back2),
                DD::ERR_SURFACENOTATTACHED
            );
            assert_eq!(refcount(ctx, front), 1);
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, back1, 0, back2),
                DD::OK
            );
            assert_eq!(refcount(ctx, front), 2, "the next in the ring (5771)");
            assert_eq!(refcount(ctx, back1), 2);
            assert_eq!(refcount(ctx, back2), 1);
            assert_eq!(IDirectDrawSurface::Release(ctx, front), 1, "5778");
            assert_eq!(IDirectDrawSurface::Release(ctx, front), 0);
            assert_eq!(IDirectDrawSurface::Release(ctx, back1), 0);
            assert_eq!(IDirectDrawSurface::Release(ctx, back2), 0);
            assert_eq!(state().surf.borrow().len(), 0, "surfaces left");
        },
    );
}

/// ddraw1.c test_surface_attachment 6365-6506: a complex primary with two back buffers (front
/// -> bb1 -> bb2 -> front); a third surface attached to the front goes in right after it, and
/// detaching it from the front gives bb1, the surface after it, the extra reference (6478);
/// attached to bb1 and detached again, the extra reference goes to bb2, not the front, whose
/// last Release still frees it (6506).
#[test]
fn detaching_from_a_complex_ring_adds_a_reference_to_the_next() {
    in_own_process(
        concat!(
            module_path!(),
            "::detaching_from_a_complex_ring_adds_a_reference_to_the_next"
        ),
        || {
            let (mut ctx, dd) = exclusive();
            let ctx = &mut ctx;
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            ctx.memory.write::<u32>(DESC + 4, 0x1 | 0x20); // CAPS | BACKBUFFERCOUNT
            ctx.memory.write::<u32>(DESC + 20, 2);
            ctx.memory.write::<u32>(DESC + 104, PRIMARY | 0x8 | 0x10); // COMPLEX | FLIP
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let front = ctx.memory.read::<u32>(OUT);
            const CAPS: u32 = 0x2080;
            ctx.memory.write::<u32>(CAPS, 0x10); // DDSCAPS_FLIP
            assert_eq!(
                IDirectDrawSurface::GetAttachedSurface(ctx, front, CAPS, OUT),
                DD::OK
            );
            let bb1 = ctx.memory.read::<u32>(OUT);
            assert_eq!(refcount(ctx, bb1), 2, "6378");
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, front, DESC), DD::OK);
            let (h, wd) = (
                ctx.memory.read::<u32>(DESC + 8),
                ctx.memory.read::<u32>(DESC + 12),
            );
            let added = surface(ctx, dd, DEVICE3D, Some((wd, h)));

            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, front, added),
                DD::OK
            );
            assert_eq!(refcount(ctx, added), 2, "6447");
            assert_eq!(refcount(ctx, bb1), 2, "6449");
            assert_eq!(
                IDirectDrawSurface::GetAttachedSurface(ctx, added, CAPS, OUT),
                DD::OK
            );
            assert_eq!(ctx.memory.read::<u32>(OUT), bb1, "6455");
            assert_eq!(IDirectDrawSurface::Release(ctx, bb1), 2, "6457");

            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, front, 0, added),
                DD::OK
            );
            assert_eq!(refcount(ctx, bb1), 3, "the next in the ring (6478)");
            assert_eq!(refcount(ctx, added), 1);

            // 6484-6506: attached after bb1 (bb1 -> added -> bb2) and detached again.
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, bb1, added),
                DD::OK
            );
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, bb1, 0, added),
                DD::OK
            );
            assert_eq!(IDirectDrawSurface::Release(ctx, bb1), 2, "6505");
            assert_eq!(IDirectDrawSurface::Release(ctx, bb1), 1);
            assert_eq!(IDirectDrawSurface::Release(ctx, front), 0, "6507");
            assert_eq!(IDirectDrawSurface::Release(ctx, added), 0, "6511");
            // The implicit bb2 went with the front although the second detach gave it an
            // extra reference (6508: "supposed to be released during surface1 destruction").
            assert_eq!(state().surf.borrow().len(), 0, "surfaces left");
        },
    );
}

/// ddraw1.c test_surface_attachment 6287-6328: front -> s5 -> s6 -> front built with
/// AddAttachedSurface; detaching s5 from the front gives s6 no extra reference: s6's own
/// attachment reference stands for its new link (6328, 6344: 2 before and after).
#[test]
fn detaching_before_an_attached_surface_adds_no_reference() {
    in_own_process(
        concat!(
            module_path!(),
            "::detaching_before_an_attached_surface_adds_no_reference"
        ),
        || {
            let (mut ctx, dd) = exclusive();
            let ctx = &mut ctx;
            let front = surface(ctx, dd, PRIMARY, None);
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory.write::<u32>(DESC, 108);
            assert_eq!(IDirectDrawSurface::GetSurfaceDesc(ctx, front, DESC), DD::OK);
            let (h, w) = (
                ctx.memory.read::<u32>(DESC + 8),
                ctx.memory.read::<u32>(DESC + 12),
            );
            let s5 = surface(ctx, dd, 0x40, Some((w, h))); // OFFSCREENPLAIN
            let s6 = surface(ctx, dd, 0x40, Some((w, h)));
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, front, s5),
                DD::OK
            );
            assert_eq!(IDirectDrawSurface::AddAttachedSurface(ctx, s5, s6), DD::OK);
            assert_eq!(refcount(ctx, s5), 2, "6326");
            assert_eq!(refcount(ctx, s6), 2, "6328");
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, front, 0, s5),
                DD::OK
            );
            assert_eq!(refcount(ctx, s5), 1, "6342");
            assert_eq!(refcount(ctx, s6), 2, "6344");
        },
    );
}

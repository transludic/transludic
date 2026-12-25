//! Round 2's review of d3d6 Flip (ddcov4): the device's render target is a surface, not the
//! object Flip moves; a chain frees what its surfaces hold now; Flip of a locked buffer is
//! refused; pixels read back through Lock follow Flip as Wine's test_flip reads them; and
//! AddAttachedSurface attaches IDirectDrawSurface4 surfaces plainly (Wine's ddraw4.c
//! test_surface_attachment) while IDirectDraw's hand-built flipping chains are refused, logged.
// Expected values from Wine's dlls/ddraw/tests/ddraw1.c test_flip and
// dlls/ddraw/tests/ddraw4.c test_surface_attachment.

use super::*;
use crate::test_util::{context_with, in_own_process};

const DESC: u32 = 0x2000;
const CAPS: u32 = 0x2100;
const OUT: u32 = 0x2110;
const LDESC: u32 = 0x2200;
/// DDLOCK_WAIT.
const WAIT: u32 = 1;

fn setup() -> Context {
    // Room for the surfaces' pixels (Lock): the heap is in guest memory.
    let ctx = context_with(0x10_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x1_0000, 0xf_0000);
    unsafe { IDirectDrawSurface4::VTABLE = 0x8300 };
    ctx
}

fn create_sized(ctx: &mut Context, caps: u32, count: Option<u32>, size: u32) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    let mut flags = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT;
    if let Some(n) = count {
        flags |= DDSD_BACKBUFFERCOUNT;
        ctx.memory.write::<u32>(DESC + 20, n);
    }
    ctx.memory.write::<[u32; 4]>(DESC, [108, flags, size, size]);
    ctx.memory.write::<u32>(DESC + 104, caps);
    create_surface(ctx, DESC).expect("CreateSurface")
}

fn create(ctx: &mut Context, caps: u32, count: Option<u32>) -> u32 {
    create_sized(ctx, caps, count, 64)
}

fn chain(ctx: &mut Context) -> (u32, u32) {
    let front = create(
        ctx,
        DDSCAPS_COMPLEX | DDSCAPS_FLIP | DDSCAPS_OFFSCREENPLAIN | DDSCAPS_3DDEVICE,
        Some(1),
    );
    ctx.memory.write::<u32>(CAPS, DDSCAPS_FLIP);
    assert_eq!(
        IDirectDrawSurface4::GetAttachedSurface(ctx, front, CAPS, OUT),
        DD_OK
    );
    let back = ctx.memory.read::<u32>(OUT);
    surface_release(ctx, back);
    (front, back)
}

/// Lock `s`, write `v` to its first pixel (16 bits), Unlock.
fn fill(ctx: &mut Context, s: u32, v: u16) {
    ctx.memory[LDESC..][..124].fill(0);
    ctx.memory.write::<u32>(LDESC, 124);
    assert_eq!(IDirectDrawSurface4::Lock(ctx, s, 0, LDESC, WAIT, 0), DD_OK);
    let bits = ctx.memory.read::<u32>(LDESC + 36);
    ctx.memory.write::<u16>(bits, v);
    assert_eq!(IDirectDrawSurface4::Unlock(ctx, s, 0), DD_OK);
}

/// Lock `s` and read its first pixel (16 bits).
fn read(ctx: &mut Context, s: u32) -> u16 {
    ctx.memory[LDESC..][..124].fill(0);
    ctx.memory.write::<u32>(LDESC, 124);
    assert_eq!(
        IDirectDrawSurface4::Lock(ctx, s, 0, LDESC, WAIT | DDLOCK_READONLY, 0),
        DD_OK
    );
    let bits = ctx.memory.read::<u32>(LDESC + 36);
    let v = ctx.memory.read::<u16>(bits);
    assert_eq!(IDirectDrawSurface4::Unlock(ctx, s, 0), DD_OK);
    v
}

/// How often a faked! site of `area` whose text starts with `what` has been hit.
fn faked_count(area: &str, what: &str) -> u64 {
    crate::faked::snapshot()
        .into_iter()
        .filter(|(_, a, w, _)| *a == area && w.starts_with(what))
        .map(|(_, _, _, n)| n)
        .sum()
}

/// Wine: dlls/ddraw/device.c d3d_device3_GetRenderTarget hands back the surface set
/// (target_public). After an odd number of flips of a one-back-buffer chain (Thief's), the back
/// buffer holds the front's old object; GetRenderTarget still names the back buffer.
#[test]
fn render_target_is_the_surface_across_flips() {
    in_own_process(
        concat!(
            module_path!(),
            "::render_target_is_the_surface_across_flips"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (front, back) = chain(ctx);
            assert_eq!(IDirect3DDevice3::SetRenderTarget(ctx, 0, back, 0), DD_OK);
            for flips in 1..=3 {
                assert_eq!(IDirectDrawSurface4::Flip(ctx, front, 0, 0), DD_OK);
                assert_eq!(IDirect3DDevice3::GetRenderTarget(ctx, 0, OUT), DD_OK);
                assert_eq!(ctx.memory.read::<u32>(OUT), back, "after {flips} flips");
                surface_release(ctx, back);
                // The device draws into the back buffer's current object.
                assert_eq!(
                    d3d9::lock().render_targets[0],
                    surf(back).map_or(0, |s| s.obj)
                );
            }
        },
    );
}

/// A chain freed after a Flip frees the objects its surfaces hold now and unbinds them: none
/// of them is left in d3d9's objects, the render target or the depth buffer.
#[test]
fn chain_frees_its_objects_after_a_flip() {
    in_own_process(
        concat!(module_path!(), "::chain_frees_its_objects_after_a_flip"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (front, back) = chain(ctx);
            assert_eq!(IDirect3DDevice3::SetRenderTarget(ctx, 0, back, 0), DD_OK);
            assert_eq!(IDirectDrawSurface4::Flip(ctx, front, 0, 0), DD_OK);
            let objs = [front, back].map(|s| surf(s).map_or(0, |x| x.obj));
            assert_eq!(objs, [back, front], "the flip swapped the objects");
            // The device holds a reference on its render target (Wine: d3d_device_init,
            // d3d_device_set_render_target): its last Release drops it, as here.
            set_device_target(ctx, 0);
            assert_eq!(surface_release(ctx, front), 0);
            assert!(surf(front).is_none() && surf(back).is_none());
            let d = d3d9::lock();
            for o in objs {
                assert!(!d.objects.contains_key(&o), "{o:#x} freed");
            }
            assert_eq!(d.render_targets[0], 0);
            drop(d);
            assert_eq!(IDirect3DDevice3::GetRenderTarget(ctx, 0, OUT), DD_OK);
            assert_eq!(ctx.memory.read::<u32>(OUT), 0);
        },
    );
}

/// A Flip while a chain buffer is locked is refused (DDERR_SURFACEBUSY, one of Flip's
/// documented codes), logged; once unlocked it flips.
#[test]
fn flip_of_a_locked_buffer_is_refused() {
    in_own_process(
        concat!(module_path!(), "::flip_of_a_locked_buffer_is_refused"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (front, back) = chain(ctx);
            let before = faked_count("d3d6", "Flip with a chain buffer locked");
            for locked in [back, front] {
                ctx.memory[LDESC..][..124].fill(0);
                ctx.memory.write::<u32>(LDESC, 124);
                assert_eq!(
                    IDirectDrawSurface4::Lock(ctx, locked, 0, LDESC, WAIT, 0),
                    DD_OK
                );
                let objs = [front, back].map(|s| surf(s).map_or(0, |x| x.obj));
                assert_eq!(
                    IDirectDrawSurface4::Flip(ctx, front, 0, 0),
                    DDERR_SURFACEBUSY
                );
                assert_eq!(objs, [front, back].map(|s| surf(s).map_or(0, |x| x.obj)));
                assert_eq!(IDirectDrawSurface4::Unlock(ctx, locked, 0), DD_OK);
                assert_eq!(IDirectDrawSurface4::Flip(ctx, front, 0, 0), DD_OK);
            }
            assert_eq!(
                faked_count("d3d6", "Flip with a chain buffer locked") - before,
                2
            );
        },
    );
}

/// Wine's test_flip (ddraw1.c:5568-5630) with one back buffer: what was written to the back
/// buffer is read from the front after a Flip, and the front's from the back buffer; a second
/// Flip turns them back. Written and read through Lock.
#[test]
fn flip_moves_locked_pixels() {
    in_own_process(
        concat!(module_path!(), "::flip_moves_locked_pixels"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (front, back) = chain(ctx);
            fill(ctx, front, 0xf800);
            fill(ctx, back, 0x07e0);
            assert_eq!(IDirectDrawSurface4::Flip(ctx, front, 0, 0), DD_OK);
            assert_eq!(read(ctx, front), 0x07e0);
            assert_eq!(read(ctx, back), 0xf800);
            fill(ctx, back, 0x001f);
            assert_eq!(IDirectDrawSurface4::Flip(ctx, front, 0, 0), DD_OK);
            assert_eq!(read(ctx, front), 0x001f);
            assert_eq!(read(ctx, back), 0x07e0);
        },
    );
}

/// Wine's ddraw4.c test_surface_attachment (8772-8830): a primary and offscreen plain surfaces
/// of the screen's size attach to each other with IDirectDrawSurface4 (caps unchanged: no
/// flipping chain); the reverse attach while attached is DDERR_SURFACEALREADYATTACHED; the
/// reverse detach DDERR_CANNOTDETACHSURFACE; another size DDERR_CANNOTATTACHSURFACE.
#[test]
fn v4_attach_is_plain() {
    in_own_process(concat!(module_path!(), "::v4_attach_is_plain"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        ctx.memory[DESC..][..108].fill(0);
        ctx.memory.write::<[u32; 2]>(DESC, [108, DDSD_CAPS]);
        ctx.memory.write::<u32>(DESC + 104, DDSCAPS_PRIMARYSURFACE);
        let s1 = create_surface(ctx, DESC).expect("the primary");
        let (w, h) = surf(s1).map_or((0, 0), |x| (x.width, x.height));
        assert_eq!(w, h.max(w), "a primary of the screen's size");
        let sized = |ctx: &mut Context, w: u32, h: u32| {
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory
                .write::<[u32; 4]>(DESC, [108, DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT, h, w]);
            ctx.memory.write::<u32>(DESC + 104, DDSCAPS_OFFSCREENPLAIN);
            create_surface(ctx, DESC).expect("CreateSurface")
        };
        let s2 = sized(ctx, w, h);
        let s3 = sized(ctx, w, h);
        let s4 = sized(ctx, 128, 128 + h);
        let caps = [s1, s2].map(|s| surf(s).map_or(0, |x| x.caps));
        assert_eq!(IDirectDrawSurface4::AddAttachedSurface(ctx, s1, s2), DD_OK);
        assert_eq!(caps, [s1, s2].map(|s| surf(s).map_or(0, |x| x.caps)));
        assert_eq!(
            IDirectDrawSurface4::AddAttachedSurface(ctx, s2, s1),
            DDERR_SURFACEALREADYATTACHED
        );
        assert_eq!(
            IDirectDrawSurface4::DeleteAttachedSurface(ctx, s1, 0, s2),
            DD_OK
        );
        assert_eq!(IDirectDrawSurface4::AddAttachedSurface(ctx, s2, s1), DD_OK);
        assert_eq!(
            IDirectDrawSurface4::DeleteAttachedSurface(ctx, s1, 0, s2),
            DDERR_CANNOTDETACHSURFACE
        );
        assert_eq!(
            IDirectDrawSurface4::DeleteAttachedSurface(ctx, s2, 0, s1),
            DD_OK
        );
        assert_eq!(IDirectDrawSurface4::AddAttachedSurface(ctx, s2, s3), DD_OK);
        assert_eq!(
            IDirectDrawSurface4::DeleteAttachedSurface(ctx, s2, 0, s3),
            DD_OK
        );
        assert_eq!(
            IDirectDrawSurface4::AddAttachedSurface(ctx, s1, s4),
            DDERR_CANNOTATTACHSURFACE
        );
        assert_eq!(
            IDirectDrawSurface4::AddAttachedSurface(ctx, s4, s1),
            DDERR_CANNOTATTACHSURFACE
        );
    });
}

/// A freed surface leaves no other surface's attachment list: a new surface at its address
/// (a Z buffer over-released, then made again on a restore) attaches (review round 3).
#[test]
fn freed_surface_leaves_attachment_lists() {
    in_own_process(
        concat!(module_path!(), "::freed_surface_leaves_attachment_lists"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let (front, back) = chain(ctx);
            let other = create(ctx, DDSCAPS_OFFSCREENPLAIN, None);
            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(ctx, back, other),
                DD_OK
            );
            // Over-released: the program's reference and the attachment's.
            surface_release(ctx, other);
            surface_release(ctx, other);
            assert!(surf(other).is_none());
            for s in [front, back] {
                assert!(
                    surf(s).is_some_and(|x| !x.attached.contains(&other)),
                    "{s:#x} no longer lists it"
                );
            }
        },
    );
}

/// IDirectDraw's chains are version 1 throughout: a plain v1 surface attaches into the chain's
/// flip ring after the back buffer and bumps back_count.
#[test]
fn v1_chain_members_are_v1() {
    in_own_process(concat!(module_path!(), "::v1_chain_members_are_v1"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        ctx.memory[DESC..][..108].fill(0);
        ctx.memory.write::<[u32; 4]>(
            DESC,
            [
                108,
                DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT | DDSD_BACKBUFFERCOUNT,
                64,
                64,
            ],
        );
        ctx.memory.write::<u32>(DESC + 20, 1);
        ctx.memory.write::<u32>(
            DESC + 104,
            DDSCAPS_COMPLEX | DDSCAPS_FLIP | DDSCAPS_OFFSCREENPLAIN,
        );
        assert_eq!(IDirectDraw::CreateSurface(ctx, 0, DESC, OUT, 0), DD_OK);
        let front = ctx.memory.read::<u32>(OUT);
        ctx.memory.write::<u32>(CAPS, DDSCAPS_FLIP);
        assert_eq!(
            IDirectDrawSurface4::GetAttachedSurface(ctx, front, CAPS, OUT),
            DD_OK
        );
        let back = ctx.memory.read::<u32>(OUT);
        assert!(surf(back).is_some_and(|x| x.v1));
        ctx.memory[DESC..][..108].fill(0);
        ctx.memory
            .write::<[u32; 4]>(DESC, [108, DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT, 64, 64]);
        ctx.memory.write::<u32>(DESC + 104, DDSCAPS_OFFSCREENPLAIN);
        assert_eq!(IDirectDraw::CreateSurface(ctx, 0, DESC, OUT, 0), DD_OK);
        let plain = ctx.memory.read::<u32>(OUT);
        assert_eq!(
            IDirectDrawSurface4::AddAttachedSurface(ctx, back, plain),
            DD_OK
        );
        assert_eq!(surf(front).map(|x| x.back_count), Some(2));
        assert_eq!(
            IDirectDrawSurface4::DeleteAttachedSurface(ctx, back, 0, plain),
            DD_OK
        );
        assert_eq!(surf(front).map(|x| x.back_count), Some(1));
    });
}

/// IDirectDraw's (version 1) plain surfaces attached to each other form a manual flipping chain
/// (Wine: ddraw_surface_attach_surface's surface_attachable_for_flip).
#[test]
fn v1_hand_built_chain_flips_and_detaches() {
    in_own_process(
        concat!(module_path!(), "::v1_hand_built_chain_flips_and_detaches"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let a = create(ctx, DDSCAPS_OFFSCREENPLAIN, None);
            let b = create(ctx, DDSCAPS_OFFSCREENPLAIN, None);
            for s in [a, b] {
                if let Some(x) = lock().surfaces.get_mut(&s) {
                    x.v1 = true;
                }
            }
            let orig_a = surf(a).map_or(0, |x| x.caps);
            let orig_b = surf(b).map_or(0, |x| x.caps);
            assert_eq!(IDirectDrawSurface4::AddAttachedSurface(ctx, a, b), DD_OK);
            assert_eq!(
                surf(a).map(|x| x.caps),
                Some(orig_a | DDSCAPS_FLIP | DDSCAPS_FRONTBUFFER)
            );
            assert_eq!(
                surf(b).map(|x| x.caps),
                Some(orig_b | DDSCAPS_FLIP | DDSCAPS_BACKBUFFER)
            );
            assert_eq!(IDirectDrawSurface4::Flip(ctx, a, 0, 0), DD_OK);
            assert_eq!(
                IDirectDrawSurface4::DeleteAttachedSurface(ctx, a, 0, b),
                DD_OK
            );
            assert_eq!(surf(a).map(|x| x.caps), Some(orig_a));
            assert_eq!(surf(b).map(|x| x.caps), Some(orig_b));
            assert_eq!(IDirectDrawSurface4::Flip(ctx, a, 0, 0), DDERR_NOTFLIPPABLE);
        },
    );
}

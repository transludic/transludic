//! Flip moves pixels along the chain, as Wine's test_flip checks with colours
//! (dlls/ddraw/tests/ddraw1.c:5568-5630): without a target each buffer takes the next one's
//! pixels and the last back buffer the front's; with one, the front and it swap. Here a
//! colour belongs to the d3d9 object a fill wrote (the pixels), and a surface's colour is that
//! of the object it holds now, so each of test_flip's fills and reads is one step below.
//! Also: the device keeps drawing into the same surface across a Flip (Wine's
//! ddraw_texture_rename_to), Flip refuses what isn't a flipping chain's front, and the chain's
//! own buffers can't be attached elsewhere or detached (Wine's ddraw_surface_attach_surface
//! and ddraw_surface_delete_attached_surface), while a DirectX 3 chain built by hand with
//! AddAttachedSurface flips and comes apart again.
// provenance: wine-informed dlls/ddraw/tests/ddraw1.c test_flip

use super::*;
use crate::test_util::{context, in_own_process};
use std::collections::HashMap;

const DESC: u32 = 0x2000;
const CAPS: u32 = 0x2100;
const OUT: u32 = 0x2110;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x80_0000);
    unsafe { IDirectDrawSurface4::VTABLE = 0x8300 };
    ctx
}

fn create(ctx: &mut Context, caps: u32, count: Option<u32>) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    let mut flags = DDSD_CAPS;
    if caps & DDSCAPS_PRIMARYSURFACE == 0 {
        flags |= DDSD_WIDTH | DDSD_HEIGHT;
    }
    if let Some(n) = count {
        flags |= DDSD_BACKBUFFERCOUNT;
        ctx.memory.write::<u32>(DESC + 20, n);
    }
    ctx.memory.write::<[u32; 4]>(DESC, [108, flags, 64, 64]);
    ctx.memory.write::<u32>(DESC + 104, caps);
    create_surface(ctx, DESC).expect("CreateSurface")
}

fn next(ctx: &mut Context, s: u32) -> u32 {
    ctx.memory.write::<u32>(CAPS, DDSCAPS_FLIP);
    assert_eq!(
        IDirectDrawSurface4::GetAttachedSurface(ctx, s, CAPS, OUT),
        DD_OK
    );
    ctx.memory.read::<u32>(OUT)
}

fn obj(s: u32) -> u32 {
    surf(s).map_or(0, |x| x.obj)
}

/// The pixels' colours: by the object holding them.
struct Colours(HashMap<u32, u32>);

impl Colours {
    fn fill(&mut self, s: u32, c: u32) {
        self.0.insert(obj(s), c & 0xff_ffff);
    }
    fn get(&self, s: u32) -> u32 {
        self.0.get(&obj(s)).copied().unwrap_or(0)
    }
}

fn flip_colours_as_wine(kind: u32) {
    let mut ctx = setup();
    let ctx = &mut ctx;
    let front = create(ctx, DDSCAPS_COMPLEX | DDSCAPS_FLIP | kind, Some(3));
    let b1 = next(ctx, front);
    let b2 = next(ctx, b1);
    let b3 = next(ctx, b2);
    let mut c = Colours(HashMap::new());
    let flip = |ctx: &mut Context, dst: u32| {
        assert_eq!(IDirectDrawSurface4::Flip(ctx, front, dst, 0), DD_OK);
    };
    // ddraw1.c:5571-5573.
    c.fill(b1, 0xffff0000);
    c.fill(b2, 0xff00ff00);
    c.fill(b3, 0xff0000ff);
    // 5575-5583.
    flip(ctx, 0);
    assert_eq!(c.get(b1), 0x0000ff00);
    assert_eq!(c.get(b2), 0x000000ff);
    c.fill(b3, 0xffff0000);
    // 5585-5592.
    flip(ctx, 0);
    assert_eq!(c.get(b1), 0x000000ff);
    assert_eq!(c.get(b2), 0x00ff0000);
    c.fill(b3, 0xff00ff00);
    // 5594-5601.
    flip(ctx, 0);
    assert_eq!(c.get(b1), 0x00ff0000);
    assert_eq!(c.get(b2), 0x0000ff00);
    c.fill(b3, 0xff0000ff);
    // 5603-5610: a flip to a back buffer swaps it and the front.
    flip(ctx, b1);
    assert_eq!(c.get(b2), 0x0000ff00);
    assert_eq!(c.get(b3), 0x000000ff);
    c.fill(b1, 0xffff0000);
    // 5612-5619.
    flip(ctx, b2);
    assert_eq!(c.get(b1), 0x00ff0000);
    assert_eq!(c.get(b3), 0x000000ff);
    c.fill(b2, 0xff00ff00);
    // 5621-5627.
    flip(ctx, b3);
    assert_eq!(c.get(b1), 0x00ff0000);
    assert_eq!(c.get(b2), 0x0000ff00);
    if kind & DDSCAPS_PRIMARYSURFACE != 0 {
        assert_eq!(
            lock().shown,
            front,
            "a primary chain's flip shows its front"
        );
    }
}

#[test]
fn primary_flip_moves_pixels_as_wine() {
    in_own_process(
        concat!(module_path!(), "::primary_flip_moves_pixels_as_wine"),
        || flip_colours_as_wine(DDSCAPS_PRIMARYSURFACE),
    );
}

#[test]
fn offscreen_flip_moves_pixels_as_wine() {
    in_own_process(
        concat!(module_path!(), "::offscreen_flip_moves_pixels_as_wine"),
        || flip_colours_as_wine(DDSCAPS_OFFSCREENPLAIN),
    );
}

#[test]
fn texture_flip_moves_pixels_as_windows() {
    in_own_process(
        concat!(module_path!(), "::texture_flip_moves_pixels_as_windows"),
        || flip_colours_as_wine(DDSCAPS_TEXTURE),
    );
}

/// The device drawing into the back buffer keeps drawing into the back buffer after a Flip:
/// its render target becomes the back buffer's new object (Wine: ddraw_texture_rename_to
/// resets the render target view that was the renamed surface's).
#[test]
fn render_target_follows_the_back_buffer() {
    in_own_process(
        concat!(module_path!(), "::render_target_follows_the_back_buffer"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let front = create(
                ctx,
                DDSCAPS_COMPLEX | DDSCAPS_FLIP | DDSCAPS_OFFSCREENPLAIN,
                Some(2),
            );
            let b1 = next(ctx, front);
            let b2 = next(ctx, b1);
            d3d9::lock().render_targets[0] = obj(b1);
            for _ in 0..3 {
                assert_eq!(IDirectDrawSurface4::Flip(ctx, front, 0, 0), DD_OK);
                assert_eq!(d3d9::lock().render_targets[0], obj(b1));
            }
            assert_ne!(obj(b1), obj(b2));
        },
    );
}

/// Wine: dlls/ddraw/surface.c ddraw_surface1_Flip: DDERR_NOTFLIPPABLE for a surface that isn't
/// flippable, and for a target that isn't a surface of the chain (an unknown one included).
#[test]
fn flip_refuses_what_isnt_a_chain() {
    in_own_process(
        concat!(module_path!(), "::flip_refuses_what_isnt_a_chain"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let plain = create(ctx, DDSCAPS_OFFSCREENPLAIN, None);
            let other = create(ctx, DDSCAPS_OFFSCREENPLAIN, None);
            assert_eq!(
                IDirectDrawSurface4::Flip(ctx, plain, 0, 0),
                DDERR_NOTFLIPPABLE
            );
            assert_eq!(
                IDirectDrawSurface4::Flip(ctx, plain, other, 0),
                DDERR_NOTFLIPPABLE
            );
            let front = create(
                ctx,
                DDSCAPS_COMPLEX | DDSCAPS_FLIP | DDSCAPS_OFFSCREENPLAIN,
                Some(1),
            );
            assert_eq!(
                IDirectDrawSurface4::Flip(ctx, front, 0x7777_0000, 0),
                DDERR_NOTFLIPPABLE
            );
            assert_eq!(
                IDirectDrawSurface4::Flip(ctx, front, other, 0),
                DDERR_NOTFLIPPABLE
            );
        },
    );
}

/// A chain's buffers stay in it: the front can't be detached from the last back buffer, nor a
/// back buffer from the front (DDERR_CANNOTDETACHSURFACE), and they can't be attached to
/// another surface (already attached) or a surface to itself. The chain still frees whole.
#[test]
fn chain_members_neither_attach_nor_detach() {
    in_own_process(
        concat!(module_path!(), "::chain_members_neither_attach_nor_detach"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let front = create(
                ctx,
                DDSCAPS_COMPLEX | DDSCAPS_FLIP | DDSCAPS_OFFSCREENPLAIN,
                Some(2),
            );
            let b1 = next(ctx, front);
            let b2 = next(ctx, b1);
            let other = create(ctx, DDSCAPS_OFFSCREENPLAIN, None);
            for (s, a) in [(b2, front), (front, b1), (b1, b2)] {
                assert_eq!(
                    IDirectDrawSurface4::DeleteAttachedSurface(ctx, s, 0, a),
                    DDERR_CANNOTDETACHSURFACE
                );
            }
            assert_eq!(
                IDirectDrawSurface4::DeleteAttachedSurface(ctx, front, 0, other),
                DDERR_CANNOTDETACHSURFACE
            );
            for a in [front, b1] {
                assert_eq!(
                    IDirectDrawSurface4::AddAttachedSurface(ctx, other, a),
                    DDERR_SURFACEALREADYATTACHED
                );
            }
            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(ctx, other, other),
                DDERR_CANNOTATTACHSURFACE
            );
            assert_eq!(surface_release(ctx, b1), 2);
            assert_eq!(surface_release(ctx, b2), 1);
            assert_eq!(surface_release(ctx, front), 0);
            for s in [front, b1, b2] {
                assert!(surf(s).is_none(), "{s:#x} freed with its chain");
            }
        },
    );
}

/// DirectX 3's chain by hand (Wine: ddraw_surface_attach_surface,
/// ddraw_surface_delete_attached_surface): two plain surfaces of one size and format, the second
/// attached to the first, become a front buffer and a back buffer, both flippable, the front
/// counting one back buffer; Flip swaps their pixels. Detached, each has its caps back and Flip
/// refuses. A surface of another size doesn't attach (DDERR_CANNOTATTACHSURFACE).
#[test]
fn hand_built_chain_flips() {
    in_own_process(concat!(module_path!(), "::hand_built_chain_flips"), || {
        let mut ctx = setup();
        let ctx = &mut ctx;
        let a = create(ctx, DDSCAPS_OFFSCREENPLAIN, None);
        let b = create(ctx, DDSCAPS_OFFSCREENPLAIN, None);
        let (caps_a, caps_b) = (surf(a).map_or(0, |s| s.caps), surf(b).map_or(0, |s| s.caps));
        assert_eq!(IDirectDrawSurface4::AddAttachedSurface(ctx, a, b), DD_OK);
        assert_eq!(
            IDirectDrawSurface4::AddAttachedSurface(ctx, a, b),
            DDERR_SURFACEALREADYATTACHED
        );
        let s = surf(a).expect("a");
        assert_eq!(s.caps, caps_a | DDSCAPS_FLIP | DDSCAPS_FRONTBUFFER);
        assert_eq!(s.back_count, 1);
        assert_eq!(
            surf(b).map_or(0, |s| s.caps),
            caps_b | DDSCAPS_FLIP | DDSCAPS_BACKBUFFER
        );
        assert_eq!(next(ctx, a), b);
        surface_release(ctx, b);
        let (oa, ob) = (obj(a), obj(b));
        assert_eq!(IDirectDrawSurface4::Flip(ctx, a, 0, 0), DD_OK);
        assert_eq!((obj(a), obj(b)), (ob, oa));
        assert_eq!(
            IDirectDrawSurface4::DeleteAttachedSurface(ctx, a, 0, b),
            DD_OK
        );
        assert_eq!(surf(a).map_or(0, |s| s.caps), caps_a);
        assert_eq!(surf(b).map_or(0, |s| s.caps), caps_b);
        assert_eq!(surf(a).map_or(9, |s| s.back_count), 0);
        assert_eq!(IDirectDrawSurface4::Flip(ctx, a, 0, 0), DDERR_NOTFLIPPABLE);

        ctx.memory[DESC..][..108].fill(0);
        ctx.memory
            .write::<[u32; 4]>(DESC, [108, DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT, 32, 32]);
        ctx.memory.write::<u32>(DESC + 104, DDSCAPS_OFFSCREENPLAIN);
        let small = create_surface(ctx, DESC).expect("CreateSurface");
        assert_eq!(
            IDirectDrawSurface4::AddAttachedSurface(ctx, a, small),
            DDERR_CANNOTATTACHSURFACE
        );
    });
}

//! AddAttachedSurface and DeleteAttachedSurface as Wine's dlls/ddraw/tests/ddraw2.c
//! test_surface_attachment has them (lines 7085-7140): an IDirectDraw2 primary and an offscreen
//! surface of the same size attach, detach, and then attach the other way round (Wine:
//! dlls/ddraw/surface.c ddraw_surface_attach_surface: only a surface with something attached to
//! it, or attached somewhere, is DDERR_SURFACEALREADYATTACHED).
// provenance: wine-informed dlls/ddraw/tests/ddraw2.c test_surface_attachment

use super::*;
use crate::test_util::{context, in_own_process};
use runtime::Context;

const HWND: u32 = 1;
const IID: u32 = 0x2000;
const OUT: u32 = 0x2010;
const DESC: u32 = 0x2100;

fn setup() -> Context {
    let ctx = context();
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x9000, 0x6000);
    crate::user32::create_host_window("t", 64, 48);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDraw2::VTABLE = 0x8104;
        IDirectDrawSurface::VTABLE = 0x8110;
    }
    ctx
}

fn rd(ctx: &Context, at: u32) -> u32 {
    ctx.memory.read::<u32>(at)
}

fn surface(ctx: &mut Context, dd2: u32, caps: u32, size: Option<(u32, u32)>) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<u32>(DESC, 108);
    match size {
        Some((w, h)) => ctx
            .memory
            .write::<[u32; 3]>(DESC + 4, [0x1 | 0x2 | 0x4, h, w]),
        None => ctx.memory.write::<u32>(DESC + 4, 0x1),
    }
    ctx.memory.write::<u32>(DESC + 104, caps);
    assert_eq!(IDirectDraw2::CreateSurface(ctx, dd2, DESC, OUT, 0), DD::OK);
    rd(ctx, OUT)
}

#[test]
fn primary_and_offscreen_attach_both_ways() {
    in_own_process(
        concat!(module_path!(), "::primary_and_offscreen_attach_both_ways"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = rd(ctx, OUT);
            let g = crate::iids::KNOWN
                .iter()
                .find(|(n, _, _)| *n == "IID_IDirectDraw2")
                .map(|(_, g, _)| *g)
                .expect("IID_IDirectDraw2");
            crate::guest::write_bytes(&mut ctx.memory, IID, &g);
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd, IID, OUT), DD::OK);
            let dd2 = rd(ctx, OUT);
            assert_eq!(
                IDirectDraw2::SetCooperativeLevel(ctx, dd2, HWND, 0x8),
                DD::OK
            );
            let primary = surface(ctx, dd2, 0x200, None);
            clear_desc(ctx);
            assert_eq!(
                IDirectDrawSurface::GetSurfaceDesc(ctx, primary, DESC),
                DD::OK
            );
            let (h, w) = (rd(ctx, DESC + 8), rd(ctx, DESC + 12));
            let off = surface(ctx, dd2, 0x40, Some((w, h)));

            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, primary, off),
                DD::OK
            );
            // ddraw2.c:7128: the reverse without detaching first.
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, off, primary),
                DD::ERR_SURFACEALREADYATTACHED
            );
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, primary, 0, off),
                DD::OK
            );
            // ddraw2.c:7133: now the other way round.
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, off, primary),
                DD::OK
            );
            // 7136: detaching reversed is refused, the right way works.
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, primary, 0, off),
                DD::ERR_CANNOTDETACHSURFACE
            );
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, off, 0, primary),
                DD::OK
            );
        },
    );
}

fn clear_desc(ctx: &mut Context) {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<u32>(DESC, 108);
}

/// One Z-buffer on two render targets (Windows: ddraw1.c test_surface_attachment 6600-6603,
/// "attaching while already attached to other surface", AddAttachedSurface and then
/// DeleteAttachedSurface on the second 3D surface DD_OK; ddraw2.c 12379 and ddraw4.c 14504 attach
/// the device's Z-buffer to a second render target; all todo_wine, Wine's first_attached check
/// answers DDERR_SURFACEALREADYATTACHED). An attachment holds a reference (ddraw1.c 6591, 6609,
/// 6615: 2 while attached, 1 detached), each target finds the Z-buffer, detaching from the first
/// leaves it on the second, and releasing the second gives its reference back.
#[test]
fn z_buffer_attaches_to_two_render_targets() {
    in_own_process(
        concat!(module_path!(), "::z_buffer_attaches_to_two_render_targets"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = rd(ctx, OUT);
            let g = crate::iids::KNOWN
                .iter()
                .find(|(n, _, _)| *n == "IID_IDirectDraw2")
                .map(|(_, g, _)| *g)
                .expect("IID_IDirectDraw2");
            crate::guest::write_bytes(&mut ctx.memory, IID, &g);
            assert_eq!(IDirectDraw::QueryInterface(ctx, dd, IID, OUT), DD::OK);
            let dd2 = rd(ctx, OUT);
            assert_eq!(
                IDirectDraw2::SetCooperativeLevel(ctx, dd2, HWND, 0x8),
                DD::OK
            );
            // OFFSCREENPLAIN | 3DDEVICE
            let rt1 = surface(ctx, dd2, 0x40 | 0x2000, Some((64, 48)));
            let rt2 = surface(ctx, dd2, 0x40 | 0x2000, Some((64, 48)));
            // A 16-bit Z-buffer: CAPS | HEIGHT | WIDTH | ZBUFFERBITDEPTH.
            ctx.memory[DESC..][..108].fill(0);
            ctx.memory
                .write::<[u32; 7]>(DESC, [108, 0x1 | 0x2 | 0x4 | 0x40, 48, 64, 0, 0, 16]);
            ctx.memory.write::<u32>(DESC + 104, 0x2_0000);
            assert_eq!(IDirectDraw2::CreateSurface(ctx, dd2, DESC, OUT, 0), DD::OK);
            let z = rd(ctx, OUT);
            let refs = |ctx: &mut Context| {
                IDirectDrawSurface::AddRef(ctx, z);
                IDirectDrawSurface::Release(ctx, z)
            };
            assert_eq!(IDirectDrawSurface::AddAttachedSurface(ctx, rt1, z), DD::OK);
            assert_eq!(IDirectDrawSurface::AddAttachedSurface(ctx, rt2, z), DD::OK);
            // 3 is extrapolated (one reference per attachment, ddraw1.c 6591/6609/6615): Wine only
            // tests the count with one attachment (2).
            assert_eq!(refs(ctx), 3);
            // The same pair again is still refused.
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, rt2, z),
                DD::ERR_SURFACEALREADYATTACHED
            );
            const CAPS: u32 = 0x2400;
            for rt in [rt1, rt2] {
                ctx.memory.write::<u32>(CAPS, 0x2_0000);
                assert_eq!(
                    IDirectDrawSurface::GetAttachedSurface(ctx, rt, CAPS, OUT),
                    DD::OK
                );
                assert_eq!(rd(ctx, OUT), z);
                IDirectDrawSurface::Release(ctx, z);
            }
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, rt1, 0, z),
                DD::OK
            );
            assert_eq!(refs(ctx), 2);
            ctx.memory.write::<u32>(CAPS, 0x2_0000);
            assert_eq!(
                IDirectDrawSurface::GetAttachedSurface(ctx, rt2, CAPS, OUT),
                DD::OK
            );
            IDirectDrawSurface::Release(ctx, z);
            assert_eq!(IDirectDrawSurface::Release(ctx, rt2), 0);
            assert_eq!(refs(ctx), 1);
            IDirectDrawSurface::Release(ctx, rt1);
            assert_eq!(IDirectDrawSurface::Release(ctx, z), 0);
        },
    );
}

/// An IDirectDraw2 (and the setup's vtables) plus the IDirectDrawSurface4 vtable for QI.
fn dd2_for_attach(ctx: &mut Context) -> u32 {
    unsafe {
        IDirectDrawSurface4::VTABLE = 0x811c;
    }
    assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
    let dd = rd(ctx, OUT);
    let g = crate::iids::KNOWN
        .iter()
        .find(|(n, _, _)| *n == "IID_IDirectDraw2")
        .map(|(_, g, _)| *g)
        .expect("IID_IDirectDraw2");
    crate::guest::write_bytes(&mut ctx.memory, IID, &g);
    assert_eq!(IDirectDraw::QueryInterface(ctx, dd, IID, OUT), DD::OK);
    let dd2 = rd(ctx, OUT);
    assert_eq!(
        IDirectDraw2::SetCooperativeLevel(ctx, dd2, HWND, 0x8),
        DD::OK
    );
    dd2
}

/// A 16-bit Z-buffer of w x h: CAPS | HEIGHT | WIDTH | ZBUFFERBITDEPTH.
fn z_buffer(ctx: &mut Context, dd2: u32, w: u32, h: u32) -> u32 {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory
        .write::<[u32; 7]>(DESC, [108, 0x1 | 0x2 | 0x4 | 0x40, h, w, 0, 0, 16]);
    ctx.memory.write::<u32>(DESC + 104, 0x2_0000);
    assert_eq!(IDirectDraw2::CreateSurface(ctx, dd2, DESC, OUT, 0), DD::OK);
    rd(ctx, OUT)
}

/// ddraw1.c test_surface_attachment 6548-6556 (and ddraw2.c 7188/7196, ddraw4.c 8871/8879,
/// ddraw7.c 8977/8985; todo_wine, the values are Windows'): on a 64x64 OFFSCREENPLAIN |
/// 3DDEVICE surface a 32x32 or a 128x128 Z-buffer is DDERR_CANNOTATTACHSURFACE, a 64x64 one
/// attaches (and detaches).
#[test]
fn z_buffer_of_another_size_cannot_attach() {
    in_own_process(
        concat!(module_path!(), "::z_buffer_of_another_size_cannot_attach"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd2 = dd2_for_attach(ctx);
            let rt = surface(ctx, dd2, 0x40 | 0x2000, Some((64, 64)));
            let small = z_buffer(ctx, dd2, 32, 32);
            let same = z_buffer(ctx, dd2, 64, 64);
            let large = z_buffer(ctx, dd2, 128, 128);
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, rt, small),
                DD::ERR_CANNOTATTACHSURFACE
            );
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, rt, same),
                DD::OK
            );
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, rt, 0, same),
                DD::OK
            );
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, rt, large),
                DD::ERR_CANNOTATTACHSURFACE
            );
        },
    );
}

/// ddraw4.c test_surface_attachment 8919-8927 (ddraw7.c 9027-9033; 8925/9031 todo_wine, the
/// values are Windows'): a Z-buffer attached through IDirectDrawSurface4, attached again through
/// IDirectDrawSurface4 is DDERR_SURFACEALREADYATTACHED, through IDirectDrawSurface
/// DDERR_CANNOTATTACHSURFACE, and IDirectDrawSurface's DeleteAttachedSurface doesn't find it
/// (DDERR_SURFACENOTATTACHED). Through IDirectDrawSurface alone, the same pair again stays
/// DDERR_SURFACEALREADYATTACHED (ddraw1.c 6597).
#[test]
fn reattach_through_another_interface_cannot_attach() {
    in_own_process(
        concat!(
            module_path!(),
            "::reattach_through_another_interface_cannot_attach"
        ),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let dd2 = dd2_for_attach(ctx);
            let rt = surface(ctx, dd2, 0x40 | 0x2000, Some((64, 64)));
            let z = z_buffer(ctx, dd2, 64, 64);
            let g = crate::iids::KNOWN
                .iter()
                .find(|(n, _, _)| *n == "IID_IDirectDrawSurface4")
                .map(|(_, g, _)| *g)
                .expect("IID_IDirectDrawSurface4");
            crate::guest::write_bytes(&mut ctx.memory, IID, &g);
            assert_eq!(
                IDirectDrawSurface::QueryInterface(ctx, rt, IID, OUT),
                DD::OK
            );
            let rt4 = rd(ctx, OUT);
            assert_eq!(IDirectDrawSurface::QueryInterface(ctx, z, IID, OUT), DD::OK);
            let z4 = rd(ctx, OUT);
            assert_ne!(z4, z);

            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(ctx, rt4, z4),
                DD::OK
            );
            assert_eq!(
                IDirectDrawSurface4::AddAttachedSurface(ctx, rt4, z4),
                DD::ERR_SURFACEALREADYATTACHED
            );
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, rt, z),
                DD::ERR_CANNOTATTACHSURFACE
            );
            assert_eq!(
                IDirectDrawSurface::DeleteAttachedSurface(ctx, rt, 0, z),
                DD::ERR_SURFACENOTATTACHED
            );
            assert_eq!(
                IDirectDrawSurface4::DeleteAttachedSurface(ctx, rt4, 0, z4),
                DD::OK
            );
            // ddraw1.c 6588-6597: attached through IDirectDrawSurface, again through it.
            assert_eq!(IDirectDrawSurface::AddAttachedSurface(ctx, rt, z), DD::OK);
            assert_eq!(
                IDirectDrawSurface::AddAttachedSurface(ctx, rt, z),
                DD::ERR_SURFACEALREADYATTACHED
            );
        },
    );
}

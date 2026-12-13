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

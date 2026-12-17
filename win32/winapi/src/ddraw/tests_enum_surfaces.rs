//! IDirectDraw::EnumSurfaces as Wine's test_enum_surfaces (dlls/ddraw/tests/ddraw1.c:13755-13915)
//! has it: DDENUMSURFACES_DOESEXIST lists only this DirectDraw object's surfaces (one an earlier
//! object made and never released isn't), ALL / MATCH / NOMATCH; DDENUMSURFACES_CANBECREATED
//! answers only with MATCH, with one trial surface for a sized description and one per display
//! mode of the current format for an unsized one, the callback getting no surface.
// provenance: wine-informed dlls/ddraw/tests/ddraw1.c test_enum_surfaces

use super::*;
use crate::test_util::{CALLBACK_3, ON_CALLBACK, context, in_own_process};
use runtime::Context;
use std::{cell::RefCell, rc::Rc};

const DESC: u32 = 0x2100;
const OUT: u32 = 0x2010;

const ALL: u32 = 1;
const MATCH: u32 = 2;
const NOMATCH: u32 = 4;
const CANBECREATED: u32 = 8;
const DOESEXIST: u32 = 0x10;

/// What the callback saw: calls, and calls handed a surface (each released, as Wine's
/// enum_surfaces_cb does).
#[derive(Default)]
struct Seen {
    n: u32,
    with_surface: u32,
}

fn count(seen: &Rc<RefCell<Seen>>) {
    let s = seen.clone();
    *s.borrow_mut() = Seen::default();
    ON_CALLBACK.with(|c| {
        *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
            let mut s = s.borrow_mut();
            s.n += 1;
            if args[0] != 0 {
                s.with_surface += 1;
                release_surface(ctx, args[0]);
            }
            ctx.cpu.regs.eax = 1; // DDENUMRET_OK
        }))
    });
}

fn desc(ctx: &mut Context, flags: u32, w: u32, h: u32, caps: u32) {
    ctx.memory[DESC..][..108].fill(0);
    ctx.memory.write::<[u32; 4]>(DESC, [108, flags, h, w]);
    ctx.memory.write::<u32>(DESC + 104, caps);
}

#[test]
fn enum_surfaces_as_wine() {
    in_own_process(concat!(module_path!(), "::enum_surfaces_as_wine"), || {
        let mut ctx = context();
        let ctx = &mut ctx;
        crate::kernel32::init_state(0, 0..0);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
        crate::user32::create_host_window("t", 640, 480);
        unsafe {
            IDirectDraw::VTABLE = 0x8100;
            IDirectDrawSurface::VTABLE = 0x8110;
            IDirectDrawSurface7::VTABLE = 0x8120;
        }
        let seen = Rc::new(RefCell::new(Seen::default()));
        let enum_ = |ctx: &mut Context, dd: u32, flags: u32, d: u32| {
            IDirectDraw::EnumSurfaces(ctx, dd, flags, d, 0, CALLBACK_3)
        };

        // An earlier object's surface, never released.
        assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
        let old = ctx.memory.read::<u32>(OUT);
        assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, old, 0, 8), DD::OK);
        desc(ctx, 0x7, 16, 16, 0x40); // OFFSCREENPLAIN
        assert_eq!(IDirectDraw::CreateSurface(ctx, old, DESC, OUT, 0), DD::OK);

        assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
        let dd = ctx.memory.read::<u32>(OUT);
        assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, 0, 8), DD::OK);
        // ddraw1.c:13780-13786: without DOESEXIST, and CANBECREATED with ALL.
        assert_eq!(enum_(ctx, dd, ALL, 0), DD::ERR_INVALIDPARAMS);
        assert_eq!(enum_(ctx, dd, CANBECREATED | ALL, 0), DD::ERR_INVALIDPARAMS);

        // 13788-13802: a 32x32 texture of three levels.
        desc(
            ctx,
            0x1 | 0x2 | 0x4 | 0x20000,
            32,
            32,
            0x1000 | 0x8 | 0x40_0000,
        );
        ctx.memory.write::<u32>(DESC + 24, 3);
        assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
        let top = ctx.memory.read::<u32>(OUT);
        count(&seen);
        assert_eq!(enum_(ctx, dd, DOESEXIST | ALL, DESC), DD::OK);
        assert_eq!(seen.borrow().with_surface, 3, "only this object's surfaces");
        count(&seen);
        assert_eq!(enum_(ctx, dd, DOESEXIST | ALL, 0), DD::OK);
        assert_eq!(seen.borrow().n, 3);
        // 13815-13826: the size matches the top level only.
        ctx.memory.write::<u32>(DESC + 4, 0x2 | 0x4);
        count(&seen);
        assert_eq!(enum_(ctx, dd, DOESEXIST | MATCH, DESC), DD::OK);
        assert_eq!(seen.borrow().n, 1);
        count(&seen);
        assert_eq!(enum_(ctx, dd, DOESEXIST | NOMATCH, DESC), DD::OK);
        assert_eq!(seen.borrow().n, 2);
        // 13840-13848: released, none.
        assert_eq!(release_surface(ctx, top), 0);
        count(&seen);
        assert_eq!(enum_(ctx, dd, DOESEXIST | ALL, 0), DD::OK);
        assert_eq!(seen.borrow().n, 0);

        // 13850-13864: CANBECREATED only with MATCH.
        desc(ctx, 0x1, 0, 0, 0x1000); // DDSD_CAPS, TEXTURE
        for f in [CANBECREATED | ALL, CANBECREATED | NOMATCH, CANBECREATED] {
            assert_eq!(enum_(ctx, dd, f, DESC), DD::ERR_INVALIDPARAMS, "{f:#x}");
        }
        // 13866-13880: no size: one call per display mode of the current format, no surface.
        count(&seen);
        assert_eq!(enum_(ctx, dd, CANBECREATED | MATCH, DESC), DD::OK);
        let modes = seen.borrow().n;
        assert_eq!(modes, 3, "the display modes of the current format");
        assert_eq!(seen.borrow().with_surface, 0);
        // 13882-13891: 32x32: one.
        ctx.memory.write::<u32>(DESC + 4, 0x1 | 0x2 | 0x4);
        ctx.memory.write::<u32>(DESC + 8, 32);
        ctx.memory.write::<u32>(DESC + 12, 32);
        count(&seen);
        assert_eq!(enum_(ctx, dd, CANBECREATED | MATCH, DESC), DD::OK);
        assert_eq!(seen.borrow().n, 1);
        // 13893-13899: with DOESEXIST too, and the surface there: still one.
        assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
        let made = ctx.memory.read::<u32>(OUT);
        count(&seen);
        assert_eq!(
            enum_(ctx, dd, CANBECREATED | DOESEXIST | MATCH, DESC),
            DD::OK
        );
        assert_eq!(seen.borrow().n, 1);
        release_surface(ctx, made);
        // 13901-13910: a FourCC that can't be made: none.
        ctx.memory.write::<u32>(DESC + 4, 0x1 | 0x2 | 0x4 | 0x1000);
        ctx.memory
            .write::<[u32; 3]>(DESC + 72, [32, 0x4, 0xdead_beef]);
        count(&seen);
        assert_eq!(enum_(ctx, dd, CANBECREATED | MATCH, DESC), DD::OK);
        assert_eq!(seen.borrow().n, 0);
    });
}

/// EnumSurfaces(CANBECREATED | MATCH) for a primary while one is live: as Wine's
/// ddraw7_EnumSurfaces, a trial primary is made, the callback runs once, and the trial is
/// released; the live primary keeps the window (ddraw_primary), so GDI frames don't paint over
/// it (review ddcov5-fixes ae6dd819: releasing the trial cleared it).
#[test]
fn can_be_created_primary_beside_a_live_one() {
    in_own_process(
        concat!(module_path!(), "::can_be_created_primary_beside_a_live_one"),
        || {
            let mut ctx = context();
            let ctx = &mut ctx;
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
            crate::user32::create_host_window("t", 640, 480);
            unsafe {
                IDirectDraw::VTABLE = 0x8100;
                IDirectDrawSurface::VTABLE = 0x8110;
                IDirectDrawSurface7::VTABLE = 0x8120;
            }
            let seen = Rc::new(RefCell::new(Seen::default()));
            assert_eq!(DirectDrawCreate(ctx, 0, OUT, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw::SetCooperativeLevel(ctx, dd, 0, 8), DD::OK);
            desc(ctx, 0x1, 0, 0, 0x200); // DDSD_CAPS, PRIMARYSURFACE
            assert_eq!(IDirectDraw::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let window = crate::user32::state().window.borrow().clone().unwrap();
            assert!(window.borrow().ddraw_primary);
            count(&seen);
            desc(ctx, 0x7, 640, 480, 0x200);
            assert_eq!(
                IDirectDraw::EnumSurfaces(ctx, dd, CANBECREATED | MATCH, DESC, 0, CALLBACK_3),
                DD::OK
            );
            assert_eq!(
                seen.borrow().n,
                1,
                "Wine: one callback for the trial primary"
            );
            assert!(
                window.borrow().ddraw_primary,
                "the live primary keeps the window"
            );
        },
    );
}

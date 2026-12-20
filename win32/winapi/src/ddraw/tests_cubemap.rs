//! A palettized cube map as Wine's dlls/ddraw/tests/dsurface.c CubeMapTest has it (lines
//! 600-635): EnumAttachedSurfaces of the root hands out the five other faces and the root's
//! first mipmap sublevel; IDirectDrawSurface7::SetPalette on the sublevel is
//! DDERR_NOTONMIPMAPSUBLEVEL (Wine: dlls/ddraw/surface.c ddraw_surface7_SetPalette), on a face
//! DD_OK with a palette reference; releasing the root frees every face and level, with their
//! palette references, so no surface of the object is left.
// provenance: wine-informed dlls/ddraw/tests/dsurface.c CubeMapTest

use super::*;
use crate::test_util::{CALLBACK_3, ON_CALLBACK, context_with, in_own_process};
use runtime::Context;
use std::{cell::RefCell, rc::Rc};

const DESC: u32 = 0x2100;
const OUT: u32 = 0x2010;
const IID: u32 = 0x2000;
const ENTRIES: u32 = 0x2800;

pub(super) fn setup() -> Context {
    // The process heap below (EnumAttachedSurfaces' descriptions, system-memory pixels) lies
    // inside guest memory, so its addresses read back what was written (issue 1496's lesson).
    let ctx = context_with(0x50_0000);
    crate::kernel32::init_state(0, 0..0);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x40_0000);
    crate::user32::create_host_window("t", 640, 480);
    unsafe {
        IDirectDraw::VTABLE = 0x8100;
        IDirectDraw7::VTABLE = 0x810c;
        IDirectDrawSurface::VTABLE = 0x8110;
        IDirectDrawSurface7::VTABLE = 0x8120;
        IDirectDrawPalette::VTABLE = 0x8128;
    }
    ctx
}

#[test]
fn palettized_cube_map_palettes_and_release() {
    in_own_process(
        concat!(module_path!(), "::palettized_cube_map_palettes_and_release"),
        || {
            let mut ctx = setup();
            let ctx = &mut ctx;
            let g = crate::iids::KNOWN
                .iter()
                .find(|(n, _, _)| *n == "IID_IDirectDraw7")
                .map(|(_, g, _)| *g)
                .expect("IID_IDirectDraw7");
            crate::guest::write_bytes(&mut ctx.memory, IID, &g);
            assert_eq!(DirectDrawCreateEx(ctx, 0, OUT, IID, 0), DD::OK);
            let dd = ctx.memory.read::<u32>(OUT);
            assert_eq!(IDirectDraw7::SetCooperativeLevel(ctx, dd, 0, 8), DD::OK);

            ctx.memory[DESC..][..124].fill(0);
            // CAPS | HEIGHT | WIDTH | PIXELFORMAT
            ctx.memory
                .write::<[u32; 4]>(DESC, [124, 0x1 | 0x2 | 0x4 | 0x1000, 128, 128]);
            let pf = DESC + 72;
            ctx.memory.write::<u32>(pf, 32);
            ctx.memory.write::<u32>(pf + 4, 0x40 | 0x20); // DDPF_RGB | DDPF_PALETTEINDEXED8
            ctx.memory.write::<u32>(pf + 12, 8);
            // TEXTURE | COMPLEX | MIPMAP | SYSTEMMEMORY; CUBEMAP | CUBEMAP_ALLFACES
            ctx.memory.write::<[u32; 2]>(
                DESC + 104,
                [0x1000 | 0x8 | 0x40_0000 | 0x800, 0x200 | 0xfc00],
            );
            assert_eq!(IDirectDraw7::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let cube = ctx.memory.read::<u32>(OUT);

            ctx.memory[ENTRIES..][..1024].fill(0);
            assert_eq!(
                IDirectDraw7::CreatePalette(ctx, dd, 0x40 | 0x4, ENTRIES, OUT, 0), // ALLOW256 | 8BIT
                DD::OK
            );
            let palette = ctx.memory.read::<u32>(OUT);

            // (width, SetPalette's result) per enumerated surface, each released as the test's
            // callback does.
            let seen: Rc<RefCell<Vec<(u32, DD)>>> = Rc::default();
            let s = seen.clone();
            ON_CALLBACK.with(|c| {
                *c.borrow_mut() = Some(Box::new(move |ctx, _addr, args| {
                    let hr = IDirectDrawSurface7::SetPalette(ctx, args[0], args[2]);
                    let width = ctx.memory.read::<u32>(args[1] + 12);
                    s.borrow_mut().push((width, hr));
                    IDirectDrawSurface7::Release(ctx, args[0]);
                    ctx.cpu.regs.eax = 1; // DDENUMRET_OK
                }))
            });
            assert_eq!(
                IDirectDrawSurface7::EnumAttachedSurfaces(ctx, cube, palette, CALLBACK_3),
                DD::OK
            );
            let seen = seen.borrow().clone();
            assert_eq!(seen.len(), 6, "{seen:?}");
            for (width, hr) in &seen {
                let want = if *width == 64 {
                    DD::ERR_NOTONMIPMAPSUBLEVEL
                } else {
                    DD::OK
                };
                assert_eq!(*hr, want, "width {width}");
            }
            // dsurface.c:617: the program's reference and the five faces'.
            IDirectDrawPalette::AddRef(ctx, palette);
            assert_eq!(IDirectDrawPalette::Release(ctx, palette), 6);

            assert_eq!(IDirectDrawSurface7::Release(ctx, cube), 0);
            // dsurface.c:620: the faces' references went with them.
            IDirectDrawPalette::AddRef(ctx, palette);
            assert_eq!(IDirectDrawPalette::Release(ctx, palette), 1);
            assert_eq!(IDirectDrawPalette::Release(ctx, palette), 0);
            // dsurface.c:635: no surface of the object is left.
            assert_eq!(state().surf.borrow().len(), 0, "surfaces left");
        },
    );
}

//! Releasing a cube map's root destroys every face and mipmap level, even ones the program still
//! holds references to: Wine's dlls/ddraw/tests/dsurface.c CubeMapTest (CubeTestLvl2Enum keeps
//! the sublevels EnumAttachedSurfaces hands it, yet dsurface.c:635 finds no surface left).
//! Wine: dlls/ddraw/surface.c ddraw_surface_cleanup destroys the implicit complex children
//! whatever their own reference counts.
// provenance: wine-informed dlls/ddraw/tests/dsurface.c CubeMapTest

use super::tests_cubemap::setup;
use super::*;
use crate::test_util::in_own_process;

const DESC: u32 = 0x2100;
const OUT: u32 = 0x2010;
const IID: u32 = 0x2000;
const CAPS: u32 = 0x2300;

#[test]
fn the_root_takes_held_faces_and_levels_with_it() {
    in_own_process(
        concat!(
            module_path!(),
            "::the_root_takes_held_faces_and_levels_with_it"
        ),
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

            // dsurface.c:499-514: 128x128 R5G6B5, TEXTURE | COMPLEX | MIPMAP | SYSTEMMEMORY,
            // CUBEMAP | CUBEMAP_ALLFACES.
            ctx.memory[DESC..][..124].fill(0);
            ctx.memory
                .write::<[u32; 4]>(DESC, [124, 0x1 | 0x2 | 0x4 | 0x1000, 128, 128]);
            let pf = DESC + 72;
            ctx.memory
                .write::<[u32; 8]>(pf, [32, 0x40, 0, 16, 0xf800, 0x07e0, 0x001f, 0]);
            ctx.memory.write::<[u32; 2]>(
                DESC + 104,
                [0x1000 | 0x8 | 0x40_0000 | 0x800, 0x200 | 0xfc00],
            );
            assert_eq!(IDirectDraw7::CreateSurface(ctx, dd, DESC, OUT, 0), DD::OK);
            let cube = ctx.memory.read::<u32>(OUT);
            assert!(state().surf.borrow().len() > 6);

            // Hold a DDSCAPS_MIPMAP attachment of the root (a face: faces are searched before
            // the root's own sublevels) and that face's first sublevel (references the program
            // never gives back, as CubeTestLvl2Enum).
            ctx.memory[CAPS..][..16].fill(0);
            ctx.memory.write::<u32>(CAPS, 0x40_0000); // DDSCAPS_MIPMAP
            assert_eq!(
                IDirectDrawSurface7::GetAttachedSurface(ctx, cube, CAPS, OUT),
                DD::OK
            );
            let level1 = ctx.memory.read::<u32>(OUT);
            assert_eq!(
                IDirectDrawSurface7::GetAttachedSurface(ctx, level1, CAPS, OUT),
                DD::OK
            );

            assert_eq!(IDirectDrawSurface7::Release(ctx, cube), 0);
            // dsurface.c:635: no surface of the object is left.
            assert_eq!(state().surf.borrow().len(), 0, "surfaces left");
        },
    );
}

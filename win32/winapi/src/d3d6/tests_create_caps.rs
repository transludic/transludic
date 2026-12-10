//! CreateSurface's caps refusals after the primary's (Wine: dlls/ddraw/surface.c
//! ddraw_surface_create): expected values ported from Wine's dlls/ddraw/tests/ddraw7.c
//! test_mipmap (9703-9705), test_create_surface_pitch (9529-9549), test_texturemanage
//! (6289-6320) and test_lock_rect's resources (13368-13379); the rows without a Wine test
//! (both memory flags, COMPLEX|FLIP|MIPMAP without TEXTURE, the cube map faces) from
//! ddraw_surface_create's checks.

use super::*;
use crate::test_util::context;

const DESC: u32 = 0x2000;

fn try_create(ctx: &mut Context, caps: u32, caps2: u32, back: Option<u32>) -> Result<u32, u32> {
    ctx.memory[DESC..][..124].fill(0);
    let mut flags = DDSD_CAPS | DDSD_WIDTH | DDSD_HEIGHT;
    if let Some(n) = back {
        flags |= DDSD_BACKBUFFERCOUNT;
        ctx.memory.write::<u32>(DESC + 20, n);
    }
    ctx.memory.write::<[u32; 4]>(DESC, [124, flags, 32, 128]);
    ctx.memory.write::<u32>(DESC + 104, caps);
    ctx.memory.write::<u32>(DESC + 108, caps2);
    create_surface(ctx, DESC)
}

#[test]
fn create_surface_caps_refusals_as_wine() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::create_surface_caps_refusals_as_wine"),
        || {
            let mut ctx = context();
            crate::kernel32::init_state(0, 0..0);
            crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x10_0000, 0x80_0000);
            unsafe { IDirectDrawSurface4::VTABLE = 0x8300 };
            let ctx = &mut ctx;
            const OFF: u32 = DDSCAPS_OFFSCREENPLAIN;
            const TEX: u32 = DDSCAPS_TEXTURE;
            const SYS: u32 = DDSCAPS_SYSTEMMEMORY;
            const VID: u32 = DDSCAPS_VIDEOMEMORY;
            const TM: u32 = DDSCAPS2_TEXTUREMANAGE;
            const D3DTM: u32 = DDSCAPS2_D3DTEXTUREMANAGE;
            let refused: &[(u32, u32, Option<u32>, u32)] = &[
                // test_mipmap: a mipmap that isn't a texture.
                (DDSCAPS_MIPMAP, 0, None, DDERR_INVALIDCAPS),
                (DDSCAPS_MIPMAP | DDSCAPS_COMPLEX, 0, None, DDERR_INVALIDCAPS),
                // ddraw_surface_create: so COMPLEX|FLIP|MIPMAP without TEXTURE is no chain.
                (
                    DDSCAPS_COMPLEX | DDSCAPS_FLIP | DDSCAPS_MIPMAP | OFF,
                    0,
                    Some(1),
                    DDERR_INVALIDCAPS,
                ),
                // ddraw_surface_create: both memories.
                (OFF | SYS | VID, 0, None, DDERR_INVALIDCAPS),
                (TEX | SYS | VID, 0, None, DDERR_INVALIDCAPS),
                // test_create_surface_pitch 9529, 9542: ALLOCONLOAD needs a texture.
                (VID | OFF | DDSCAPS_ALLOCONLOAD, 0, None, DDERR_INVALIDCAPS),
                (SYS | OFF | DDSCAPS_ALLOCONLOAD, 0, None, DDERR_INVALIDCAPS),
                // ddraw_surface_create: cube map faces without CUBEMAP; a cube map without faces.
                (TEX, DDSCAPS2_CUBEMAP_ALLFACES, None, DDERR_INVALIDCAPS),
                (TEX, 0x400, None, DDERR_INVALIDCAPS),
                (
                    TEX | DDSCAPS_COMPLEX,
                    DDSCAPS2_CUBEMAP,
                    None,
                    DDERR_INVALIDPARAMS,
                ),
                // test_texturemanage: managed needs a texture and no memory flag.
                (SYS | TEX, TM, None, DDERR_INVALIDCAPS),
                (SYS | TEX, D3DTM, None, DDERR_INVALIDCAPS),
                (VID | TEX, TM, None, DDERR_INVALIDCAPS),
                (VID | TEX, D3DTM, None, DDERR_INVALIDCAPS),
                (0, TM, None, DDERR_INVALIDCAPS),
                (0, D3DTM, None, DDERR_INVALIDCAPS),
                (SYS, TM, None, DDERR_INVALIDCAPS),
                (VID, D3DTM, None, DDERR_INVALIDCAPS),
                // test_lock_rect's resources: WRITEONLY without TEXTUREMANAGE.
                (OFF | SYS | DDSCAPS_WRITEONLY, 0, None, DDERR_INVALIDCAPS),
                (OFF | VID | DDSCAPS_WRITEONLY, 0, None, DDERR_INVALIDCAPS),
                (TEX | SYS | DDSCAPS_WRITEONLY, 0, None, DDERR_INVALIDCAPS),
                (TEX | VID | DDSCAPS_WRITEONLY, 0, None, DDERR_INVALIDCAPS),
            ];
            for &(caps, caps2, back, hr) in refused {
                assert_eq!(
                    try_create(ctx, caps, caps2, back),
                    Err(hr),
                    "caps {caps:#x} caps2 {caps2:#x}"
                );
            }
            let made: &[(u32, u32)] = &[
                // test_create_surface_pitch 9532; test_texturemanage's DD_OK rows;
                // test_lock_rect's managed write-only texture.
                (VID | TEX | DDSCAPS_ALLOCONLOAD, 0),
                (TEX, TM),
                (TEX, D3DTM),
                (VID | TEX, 0),
                (SYS | TEX, 0),
                (TEX | DDSCAPS_WRITEONLY, TM),
            ];
            for &(caps, caps2) in made {
                assert!(
                    try_create(ctx, caps, caps2, None).is_ok(),
                    "caps {caps:#x} caps2 {caps2:#x} made"
                );
            }
        },
    );
}

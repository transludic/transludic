//! IDirect3DCubeTexture8::GetLevelDesc as Wine's d3d8_texture_cube_GetLevelDesc
//! (dlls/d3d8/texture.c; issue 1041): a level of the first face; a level past the texture's
//! levels is D3DERR_INVALIDCALL, not another face's level.

use super::*;

#[test]
fn cube_level_desc_stays_on_its_levels() {
    in_own_process(
        concat!(module_path!(), "::cube_level_desc_stays_on_its_levels"),
        || {
            let mut ctx = setup();
            let (_d3d, dev) = device(&mut ctx);
            // One level: GetLevelDesc(1..5) would have read faces 1..5's level 0.
            assert_eq!(
                IDirect3DDevice8::CreateCubeTexture(
                    &mut ctx,
                    dev,
                    4,
                    1,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_MANAGED,
                    OUT
                ),
                S_OK
            );
            let c = out(&ctx);
            assert_eq!(IDirect3DCubeTexture8::GetLevelDesc(&mut ctx, c, 0, A), S_OK);
            for level in 1..7 {
                assert_eq!(
                    IDirect3DCubeTexture8::GetLevelDesc(&mut ctx, c, level, A),
                    D3DERR_INVALIDCALL,
                    "level {level}"
                );
            }
            // Three levels: level 2 is the 1x1 one.
            assert_eq!(
                IDirect3DDevice8::CreateCubeTexture(
                    &mut ctx,
                    dev,
                    4,
                    3,
                    0,
                    D3DFMT_A8R8G8B8,
                    D3DPOOL_MANAGED,
                    OUT
                ),
                S_OK
            );
            let c3 = out(&ctx);
            assert_eq!(
                IDirect3DCubeTexture8::GetLevelDesc(&mut ctx, c3, 2, A),
                S_OK
            );
            assert_eq!(ctx.memory.read::<[u32; 8]>(A)[6..], [1, 1]);
            assert_eq!(
                IDirect3DCubeTexture8::GetLevelDesc(&mut ctx, c3, 3, A),
                D3DERR_INVALIDCALL
            );
        },
    );
}

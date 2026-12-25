//! D3DXCheckTextureRequirements and D3DXCreateTexture record their differences from Wine
//! (texture.c) as faked! sites (issue 997).

use super::*;
use crate::test_util::in_own_process;

/// How often a faked! site of area d3dx9 whose text starts with `what` has been hit.
fn hits(what: &str) -> u64 {
    crate::faked::snapshot()
        .iter()
        .filter(|s| s.1 == "d3dx9" && s.2.starts_with(what))
        .map(|s| s.3)
        .sum()
}

#[test]
fn texture_requirement_differences_are_recorded() {
    in_own_process(
        concat!(
            module_path!(),
            "::texture_requirement_differences_are_recorded"
        ),
        || {
            let mut ctx = super::image_tests::big_context();
            let before = hits("D3DXCheckTextureRequirements:");
            assert_eq!(
                D3DXCheckTextureRequirements(&mut ctx, 0, 0, 0, 0, 0, 0, 0),
                S_OK
            );
            assert_eq!(hits("D3DXCheckTextureRequirements:"), before + 1);
            let before = hits("D3DXCreateTexture:");
            D3DXCreateTexture(&mut ctx, 0, 4, 4, 1, 0, d3d9::D3DFMT_A8R8G8B8, 0, 0);
            assert_eq!(hits("D3DXCreateTexture:"), before + 1);
        },
    );
}

//! D3DXCheckTextureRequirements and D3DXCreateTexture record the answers that differ from
//! Wine's as faked! sites (issue 997). The rows' Wine answers are those of
//! dlls/d3dx9_36/tests/texture.c test_D3DXCheckTextureRequirements.

use super::image_tests::big_context;
use super::*;
use crate::test_util::in_own_process;

/// A device the d3d9 layer takes (it doesn't look at the handle).
const DEV: u32 = 0x77;
const OUT: u32 = 0x3000;
const D3DUSAGE_WRITEONLY: u32 = 8;
const D3DUSAGE_AUTOGENMIPMAP: u32 = 0x400;

/// How often a faked! site of area d3dx9 whose text starts with `what` has been hit.
fn hits(what: &str) -> u64 {
    crate::faked::snapshot()
        .iter()
        .filter(|s| s.1 == "d3dx9" && s.2.starts_with(what))
        .map(|s| s.3)
        .sum()
}

/// D3DXCheckTextureRequirements(device, width, height, levels, usage, NULL format): whether it was
/// recorded as differing, and what it wrote.
fn check(
    ctx: &mut runtime::Context,
    device: u32,
    width: Option<u32>,
    height: Option<u32>,
    levels: Option<u32>,
    usage: u32,
) -> (bool, [u32; 3]) {
    let before = hits("D3DXCheckTextureRequirements:");
    let mut at = [0u32; 3];
    for (i, v) in [width, height, levels].into_iter().enumerate() {
        if let Some(v) = v {
            at[i] = OUT + 4 * i as u32;
            ctx.memory.write::<u32>(at[i], v);
        }
    }
    let r = D3DXCheckTextureRequirements(ctx, device, at[0], at[1], at[2], usage, 0, 0);
    assert_eq!(r, S_OK);
    let got = [0, 1, 2].map(|i| {
        if at[i] != 0 {
            ctx.memory.read::<u32>(at[i])
        } else {
            0
        }
    });
    (hits("D3DXCheckTextureRequirements:") > before, got)
}

#[test]
fn checked_requirements_that_differ_are_recorded() {
    in_own_process(
        concat!(
            module_path!(),
            "::checked_requirements_that_differ_are_recorded"
        ),
        || {
            let mut ctx = big_context();
            let c = &mut ctx;
            let d = D3DX_DEFAULT;
            // Wine's answers: both sizes D3DX_DEFAULT is 256x256, as ours; a mip count of 20
            // with the default sizes is 9, as ours.
            assert_eq!(
                check(c, DEV, Some(d), Some(d), None, 0),
                (false, [256, 256, 0])
            );
            assert_eq!(check(c, DEV, None, None, Some(20), 0), (false, [0, 0, 9]));
            assert_eq!(check(c, DEV, None, None, Some(0), 0), (false, [0, 0, 9]));
            // Wine: a size of 0 is 1.
            assert!(check(c, DEV, Some(d), Some(0), None, 0).0);
            assert!(check(c, DEV, Some(0), Some(0), None, 0).0);
            // Wine: a NULL device and these usages are D3DERR_INVALIDCALL.
            assert!(check(c, 0, None, None, None, 0).0);
            assert!(check(c, DEV, None, None, None, D3DUSAGE_WRITEONLY).0);
            // Wine: D3DUSAGE_AUTOGENMIPMAP with 2 or more levels is 0 levels.
            assert!(check(c, DEV, None, None, Some(2), D3DUSAGE_AUTOGENMIPMAP).0);
        },
    );
}

#[test]
fn created_textures_that_differ_are_recorded() {
    in_own_process(
        concat!(
            module_path!(),
            "::created_textures_that_differ_are_recorded"
        ),
        || {
            let mut ctx = big_context();
            let c = &mut ctx;
            let create = |c: &mut runtime::Context, device: u32, w: u32, h: u32| {
                let before = hits("D3DXCreateTexture:");
                D3DXCreateTexture(c, device, w, h, 1, 0, d3d9::D3DFMT_A8R8G8B8, 0, 0);
                hits("D3DXCreateTexture:") > before
            };
            assert!(!create(c, DEV, 256, 256));
            assert!(!create(c, DEV, 4, 4));
            assert!(create(c, DEV, 0, 4));
            assert!(create(c, 0, 4, 4));
        },
    );
}

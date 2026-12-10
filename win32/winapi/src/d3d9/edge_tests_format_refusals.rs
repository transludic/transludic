//! CheckDeviceFormat's deliberate refusals, logged as faked! (issue 1284): sRGB reads and
//! writes (not implemented) and depth formats as textures (not compared as hardware shadow
//! maps), L8/G16R16/A16B16G16R16 render targets and filtering 32-bit float formats, where Wine
//! says yes. Wine's visual.c srgbtexture_test, volume_srgb_test and
//! shadow_test skip on them.

use super::*;

const SRGBREAD: u32 = 0x1_0000;
const TEXTURE: u32 = 3;
const VOLUMETEXTURE: u32 = 4;
const D24S8: u32 = 75;

fn logged(what: &str) -> bool {
    crate::faked::snapshot()
        .iter()
        .any(|&(_, area, w, n)| area == "d3d9" && w.contains(what) && n > 0)
}

#[test]
fn srgb_and_depth_texture_refusals_are_logged() {
    let refused = D3DERR_NOTAVAILABLE;
    assert_eq!(
        check_format(
            0,
            D3DFMT_X8R8G8B8,
            SRGBREAD,
            TEXTURE,
            D3DFMT_A8R8G8B8,
            false
        ),
        refused
    );
    assert_eq!(
        check_format(
            0,
            D3DFMT_X8R8G8B8,
            SRGBREAD,
            VOLUMETEXTURE,
            D3DFMT_A8R8G8B8,
            false
        ),
        refused
    );
    assert!(logged("SRGBREAD/SRGBWRITE refused"));
    assert_eq!(
        check_format(0, D3DFMT_X8R8G8B8, 0, TEXTURE, D24S8, false),
        refused
    );
    assert!(logged("a depth format as a texture refused"));
    const RENDERTARGET: u32 = 1;
    const QUERY_FILTER: u32 = 0x2_0000;
    assert_eq!(
        check_format(
            0,
            D3DFMT_X8R8G8B8,
            RENDERTARGET,
            TEXTURE,
            format::fmt::G16R16,
            false
        ),
        refused
    );
    assert!(logged("G16R16/A16B16G16R16 render targets refused"));
    assert_eq!(
        check_format(
            0,
            D3DFMT_X8R8G8B8,
            QUERY_FILTER,
            TEXTURE,
            format::fmt::R32F,
            false
        ),
        refused
    );
    assert!(logged(
        "filtering or blending a 32-bit float format refused"
    ));
    // Plain textures are still fine.
    assert_eq!(
        check_format(0, D3DFMT_X8R8G8B8, 0, TEXTURE, D3DFMT_A8R8G8B8, false),
        S_OK
    );
}

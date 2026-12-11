//! XYZRHW vertices drawn without a depth test (VsKey::rhw_flat_z): z is clamped into the depth
//! range, not flattened to 0, because our table fog reads the window depth. Wine's d3d8
//! visual.c (1342, 6774) and d3d9 visual.c (2383 test_table_fog_zw, 20531 test_fog's
//! transformed table fog) failed with z flattened: every pixel got z 0's fog.

use super::ffp::{self, VsKey};
use super::ffp_wgsl::{self, Inputs};

fn key() -> VsKey {
    VsKey {
        rhw: true,
        rhw_flat_z: true,
        diffuse: true,
        ..Default::default()
    }
}

#[test]
fn glsl_rhw_unclipped_z_keeps_its_depth() {
    let g = ffp::vertex(&key());
    assert!(g.contains("clip.z = max(min(clip.z, clip.w), 0.0);"), "{g}");
    assert!(!g.contains("clip.z = 0.0;"), "{g}");
}

#[test]
fn wgsl_rhw_unclipped_z_keeps_its_depth() {
    let (g, _) = ffp_wgsl::vertex(&key(), &Inputs::default());
    assert!(g.contains("clip.z = max(min(clip.z, clip.w), 0.0);"), "{g}");
    assert!(!g.contains("clip.z = 0.0;"), "{g}");
}

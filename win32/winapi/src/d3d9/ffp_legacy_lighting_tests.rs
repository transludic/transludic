//! DirectDraw's lighting before IDirectDraw7 (VsKey::legacy_lighting; Wine:
//! WINED3D_LEGACY_FFP_LIGHTING): a point or spot light's attenuation is
//! c + l*d' + q*d'^2 over d' = (range - d) / range, not its reciprocal over d, and a material
//! of power 0 has no specular. Wine's ddraw2.c test_specular_lighting (8767: point light,
//! 0x070707 for Windows' 0x090909) failed with d3d9's attenuation.

use super::ffp::{self, VsKey};
use super::ffp_wgsl::{self, Inputs};

fn key(legacy: bool) -> VsKey {
    let mut k = VsKey {
        lighting: true,
        normal: true,
        specular_enable: true,
        legacy_lighting: legacy,
        ..Default::default()
    };
    k.lights[0] = 1; // a point light
    k
}

#[test]
fn glsl_legacy_point_attenuation() {
    let g = ffp::vertex(&key(true));
    assert!(
        g.contains("dst.y = (u_light_att[0].x - dst.y) / u_light_att[0].x;"),
        "{g}"
    );
    assert!(g.contains("att = dot(dst, u_light_att[0].yzw);"), "{g}");
    assert!(g.contains("&& u_mat_power > 0.0"), "{g}");
    let g = ffp::vertex(&key(false));
    assert!(
        g.contains("att = 1.0 / dot(dst, u_light_att[0].yzw);"),
        "{g}"
    );
    assert!(!g.contains("u_mat_power > 0.0"), "{g}");
}

#[test]
fn wgsl_legacy_point_attenuation() {
    let (g, _) = ffp_wgsl::vertex(&key(true), &Inputs::default());
    assert!(
        g.contains(") / ") && g.contains("dst.z = dst.y * dst.y;"),
        "{g}"
    );
    assert!(!g.contains("att = 1.0 / dot(dst"), "{g}");
    assert!(g.contains(" > 0.0) {"), "{g}");
    let (g, _) = ffp_wgsl::vertex(&key(false), &Inputs::default());
    assert!(g.contains("att = 1.0 / dot(dst"), "{g}");
    assert!(!g.contains("dst.z = dst.y * dst.y;"), "{g}");
}

/// D3DLIGHT_PARALLELPOINT (4; Wine's ddraw2.c test_specular_lighting case 3, 8767): lit from
/// the direction of its position, unattenuated; it was drawn as a directional light.
#[test]
fn parallel_point_lights_from_its_position() {
    let mut k = key(true);
    k.lights[0] = 4;
    let g = ffp::vertex(&k);
    assert!(
        g.contains("dir = ffp_normalize(u_light_pos[0].xyz);"),
        "{g}"
    );
    assert!(!g.contains("u_light_dir[0]"), "{g}");
    let (g, _) = ffp_wgsl::vertex(&k, &Inputs::default());
    assert!(g.contains("att = 1.0; dir = ffp_normalize("), "{g}");
    assert!(!g.contains("dir = ffp_normalize(-"), "{g}");
}

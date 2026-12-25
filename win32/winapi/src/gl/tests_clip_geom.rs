//! Tests for eye-space Sutherland-Hodgman geometry clipping on compat (A4-06).

use super::super::draw::clip_triangles_compat;
use super::*;

#[test]
fn compat_geometry_clip_produces_exact_boundary_vertices() {
    let v = |x: f32, y: f32| -> ImmVertex {
        let mut out: ImmVertex = [0.0; 4 + 4 + 4 + 4 * UNITS];
        out[0] = x;
        out[1] = y;
        out[3] = 1.0;
        out
    };
    let quad = [v(-1.0, -1.0), v(1.0, -1.0), v(1.0, 1.0), v(-1.0, 1.0)];
    let mut planes = [[0.0f64; 4]; 6];
    planes[0] = [-1.0, 0.0, 0.0, 0.5]; // x <= 0.5
    let out = clip_triangles_compat(e::QUADS, &quad, &IDENTITY, 1, &planes).unwrap();
    assert!(!out.is_empty());
    assert!(out.len() % 3 == 0);
    assert!(
        out.iter().all(|v| v[0] <= 0.50001),
        "all clipped vertices must have x <= 0.5"
    );
    assert!(
        out.iter().any(|v| (v[0] - 0.5).abs() < 1e-5),
        "clipped polygon must place vertices right on x = 0.5"
    );
}

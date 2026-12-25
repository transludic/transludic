//! Tests for glShadeModel(GL_FLAT / GL_SMOOTH) on the compatibility front (A4-11).

use super::super::draw::expand_flat;
use super::*;

fn vert(x: f32, col: [f32; 4]) -> ImmVertex {
    let mut v: ImmVertex = [0.0; 4 + 4 + 4 + 4 * UNITS];
    v[0] = x;
    v[3] = 1.0;
    if let Some(dst) = v.get_mut(4..8) {
        for (d, &s) in dst.iter_mut().zip(&col) {
            *d = s;
        }
    }
    v
}

#[test]
fn shade_model_state_and_errors() {
    let _g = TEST_SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    let mut ctx = crate::test_util::context();
    fresh();

    const GL_FLAT: u32 = 0x1D00;
    const GL_SMOOTH: u32 = 0x1D01;
    const GL_SHADE_MODEL: u32 = 0x0B54;

    assert_eq!(
        with(|f| get(f, GL_SHADE_MODEL)).flatten(),
        Some(vec![GL_SMOOTH as f32])
    );
    glShadeModel(&mut ctx, GL_FLAT);
    assert_eq!(glGetError(&mut ctx), 0);
    assert_eq!(
        with(|f| get(f, GL_SHADE_MODEL)).flatten(),
        Some(vec![GL_FLAT as f32])
    );
    glShadeModel(&mut ctx, 0x9999);
    assert_eq!(glGetError(&mut ctx), 0x0500); // GL_INVALID_ENUM
    assert_eq!(
        with(|f| get(f, GL_SHADE_MODEL)).flatten(),
        Some(vec![GL_FLAT as f32])
    );
}

#[test]
fn expand_flat_obeys_gl_provoking_vertex_table() {
    let r = [1.0, 0.0, 0.0, 1.0];
    let g = [0.0, 1.0, 0.0, 1.0];
    let b = [0.0, 0.0, 1.0, 1.0];
    let y = [1.0, 1.0, 0.0, 1.0];

    // GL_TRIANGLES: 3rd vertex provokes.
    let (m, out) = expand_flat(e::TRIANGLES, &[vert(0.0, r), vert(1.0, g), vert(2.0, b)]).unwrap();
    assert_eq!(m, e::TRIANGLES);
    assert_eq!(out.len(), 3);
    assert!(out.iter().all(|v| v[4..8] == b));

    // GL_QUADS: 4th vertex provokes both triangles.
    let (m, out) = expand_flat(
        e::QUADS,
        &[vert(0.0, r), vert(1.0, g), vert(2.0, b), vert(3.0, y)],
    )
    .unwrap();
    assert_eq!(m, e::TRIANGLES);
    assert_eq!(out.len(), 6);
    assert!(out.iter().all(|v| v[4..8] == y));

    // GL_POLYGON: 1st vertex provokes (GL 1.1 table 2.9).
    let (m, out) = expand_flat(
        e::POLYGON,
        &[vert(0.0, r), vert(1.0, g), vert(2.0, b), vert(3.0, y)],
    )
    .unwrap();
    assert_eq!(m, e::TRIANGLES);
    assert_eq!(out.len(), 6);
    assert!(out.iter().all(|v| v[4..8] == r));

    // GL_TRIANGLE_STRIP: tri 0 -> vert 2 (b), tri 1 -> vert 3 (y) with flipped winding (v2, v1, v3).
    let (_, out) = expand_flat(
        e::TRIANGLE_STRIP,
        &[vert(0.0, r), vert(1.0, g), vert(2.0, b), vert(3.0, y)],
    )
    .unwrap();
    assert_eq!(out.len(), 6);
    assert!(out[0..3].iter().all(|v| v[4..8] == b));
    assert!(out[3..6].iter().all(|v| v[4..8] == y));
    assert_eq!([out[3][0], out[4][0], out[5][0]], [2.0, 1.0, 3.0]);

    // GL_LINE_LOOP: closing edge uses vertex 0 (r).
    let (m, out) = expand_flat(e::LINE_LOOP, &[vert(0.0, r), vert(1.0, g), vert(2.0, b)]).unwrap();
    assert_eq!(m, e::LINES);
    assert_eq!(out.len(), 6);
    assert!(out[0..2].iter().all(|v| v[4..8] == g));
    assert!(out[2..4].iter().all(|v| v[4..8] == b));
    assert!(out[4..6].iter().all(|v| v[4..8] == r));
}

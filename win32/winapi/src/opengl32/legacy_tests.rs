//! legacy.rs on a real GLES 3 context (EGL surfaceless; skipped without one), and the GL 1.1
//! commands the top-20 games need that had no test (coverage/top20-80/opengl32.tsv). Expected
//! values come from the GL 1.1 specification (sections and state tables cited at each check)
//! and Mesa where the specification leaves a choice (cited), never from this implementation's
//! output. Each test runs in a process of its own.

use super::super::front::{GL, Gl};
use super::super::render::Renderer;
use super::super::*;
use super::{Map, bernstein, eval_map};

const SCRATCH: u32 = 0x4000;
const DATA: u32 = 0x5000;
const GL_NO_ERROR: u32 = 0;
const GL_INVALID_ENUM: u32 = 0x0500;
const GL_INVALID_VALUE: u32 = 0x0501;
const GL_INVALID_OPERATION: u32 = 0x0502;
const GL_STACK_UNDERFLOW: u32 = 0x0504;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_FLOAT: u32 = 0x1406;
const GL_SHORT: u32 = 0x1402;
const GL_TRIANGLES: u32 = 4;
const GL_QUADS: u32 = 7;
const GL_TEXTURE_2D: u32 = 0x0de1;

fn setup() -> Option<Context> {
    crate::kernel32::init_state(0, 0..0);
    let glc = match super::super::egl::create() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("no EGL context, skipped: {e}");
            return None;
        }
    };
    let r = Renderer::new(glc, 64, 64).ok()?;
    GL.with_borrow_mut(|g| *g = Some(Gl::new(r)));
    let ctx = crate::test_util::context_with(0x10_0000);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0xc_0000);
    Some(ctx)
}

fn run(name: &str, f: impl FnOnce(&mut Context)) {
    crate::test_util::in_own_process(name, || {
        let Some(mut ctx) = setup() else { return };
        f(&mut ctx);
    });
}

fn floats(ctx: &mut Context, pname: u32, n: u32) -> Vec<f32> {
    glGetFloatv(ctx, pname, SCRATCH);
    (0..n)
        .map(|i| ctx.memory.read::<f32>(SCRATCH + 4 * i))
        .collect()
}

fn ints(ctx: &mut Context, pname: u32, n: u32) -> Vec<i32> {
    glGetIntegerv(ctx, pname, SCRATCH);
    (0..n)
        .map(|i| ctx.memory.read::<i32>(SCRATCH + 4 * i))
        .collect()
}

fn doubles(ctx: &Context, at: u32, n: u32) -> Vec<f64> {
    (0..n).map(|i| ctx.memory.read::<f64>(at + 8 * i)).collect()
}

fn put<T: Copy + zerocopy::IntoBytes + zerocopy::Immutable>(ctx: &mut Context, at: u32, v: &[T]) {
    let size = std::mem::size_of::<T>() as u32;
    for (i, x) in v.iter().enumerate() {
        ctx.memory.write::<T>(at + size * i as u32, *x);
    }
}

fn err(ctx: &mut Context) -> u32 {
    glGetError(ctx)
}

/// The center pixel after drawing what's pending.
fn center() -> [u8; 4] {
    let mut px = [0u8; 4];
    GL.with_borrow_mut(|g| {
        let g = g.as_mut().unwrap();
        g.flush();
        g.r.read_rect(32, 32, 1, 1, &mut px)
    });
    px
}

fn clear_black(ctx: &mut Context) {
    glClearColor(ctx, 0., 0., 0., 1.);
    glClear(ctx, GL_COLOR_BUFFER_BIT);
}

/// 4.3.1: GL_ACCUM_CLEAR_VALUE starts (0, 0, 0, 0) and is clamped to [-1, 1];
/// GL_INDEX_CLEAR_VALUE starts 0; GL_INDEX_WRITEMASK starts all ones (4.2.3, table 6.21).
#[test]
fn clear_accum_clear_index_and_index_mask() {
    run(
        concat!(module_path!(), "::clear_accum_clear_index_and_index_mask"),
        |ctx| {
            assert_eq!(floats(ctx, 0x0b80, 4), [0.; 4]);
            glClearAccum(ctx, 2., -3., 0.5, 0.25);
            assert_eq!(floats(ctx, 0x0b80, 4), [1., -1., 0.5, 0.25]);
            assert_eq!(floats(ctx, 0x0c20, 1), [0.]);
            glClearIndex(ctx, 3.5);
            assert_eq!(floats(ctx, 0x0c20, 1), [3.5]);
            assert_eq!(ints(ctx, 0x0c21, 1), [-1]);
            glIndexMask(ctx, 0xf0);
            assert_eq!(ints(ctx, 0x0c21, 1), [0xf0]);
            assert_eq!(err(ctx), GL_NO_ERROR);
            // Between glBegin and glEnd: GL_INVALID_OPERATION, the value kept (2.6.3).
            glBegin(ctx, GL_TRIANGLES);
            glClearAccum(ctx, 0., 0., 0., 0.);
            glEnd(ctx);
            assert_eq!(err(ctx), GL_INVALID_OPERATION);
            assert_eq!(floats(ctx, 0x0b80, 4), [1., -1., 0.5, 0.25]);
        },
    );
}

/// 3.6.3, tables 3.2 and 6.17: scales start 1, biases 0; each pixel map has one entry, 0.
/// Maps to colors clamp to [0, 1] and read back as unsigned shorts scaled by 65535 (6.1.3,
/// table 2.6; Mesa FLOAT_TO_USHORT rounds); index maps read back as the integers they hold.
/// A map from indices of a size that isn't a power of two is GL_INVALID_VALUE.
#[test]
fn pixel_transfer_and_pixel_maps() {
    run(
        concat!(module_path!(), "::pixel_transfer_and_pixel_maps"),
        |ctx| {
            const GL_RED_SCALE: u32 = 0x0d14;
            const GL_RED_BIAS: u32 = 0x0d15;
            const GL_MAP_COLOR: u32 = 0x0d10;
            const R_TO_R: u32 = 0x0c76;
            const I_TO_I: u32 = 0x0c70;
            assert_eq!(floats(ctx, GL_RED_SCALE, 1), [1.]);
            assert_eq!(floats(ctx, GL_RED_BIAS, 1), [0.]);
            glPixelTransferf(ctx, GL_RED_SCALE, 2.);
            glPixelTransferf(ctx, GL_MAP_COLOR, 5.);
            assert_eq!(floats(ctx, GL_RED_SCALE, 1), [2.]);
            assert_eq!(ints(ctx, GL_MAP_COLOR, 1), [1]);
            assert_eq!(err(ctx), GL_NO_ERROR);
            glPixelTransferf(ctx, 0x1234, 1.);
            assert_eq!(err(ctx), GL_INVALID_ENUM);

            assert_eq!(ints(ctx, 0x0cb6, 1), [1]); // GL_PIXEL_MAP_R_TO_R_SIZE
            glGetPixelMapusv(ctx, R_TO_R, SCRATCH);
            assert_eq!(ctx.memory.read::<u16>(SCRATCH), 0);
            put(ctx, DATA, &[0.5f32, 2.0]);
            glPixelMapfv(ctx, R_TO_R, 2, DATA);
            assert_eq!(err(ctx), GL_NO_ERROR);
            assert_eq!(ints(ctx, 0x0cb6, 1), [2]);
            glGetPixelMapusv(ctx, R_TO_R, SCRATCH);
            assert_eq!(
                [
                    ctx.memory.read::<u16>(SCRATCH),
                    ctx.memory.read::<u16>(SCRATCH + 2)
                ],
                [32768, 65535]
            );
            put(ctx, DATA, &[7.0f32, 300.0]);
            glPixelMapfv(ctx, I_TO_I, 2, DATA);
            glGetPixelMapusv(ctx, I_TO_I, SCRATCH);
            assert_eq!(
                [
                    ctx.memory.read::<u16>(SCRATCH),
                    ctx.memory.read::<u16>(SCRATCH + 2)
                ],
                [7, 300]
            );
            glPixelMapfv(ctx, I_TO_I, 3, DATA);
            assert_eq!(err(ctx), GL_INVALID_VALUE);
            glGetPixelMapusv(ctx, 0x1234, SCRATCH);
            assert_eq!(err(ctx), GL_INVALID_ENUM);
        },
    );
}

/// 3.5.2 and table 6.13: the stipple starts all ones; glGetPolygonStipple returns the pattern
/// set, packed with GL_PACK_ALIGNMENT (an 8-byte alignment pads each 4-byte row to 8).
#[test]
fn polygon_stipple_round_trip() {
    run(
        concat!(module_path!(), "::polygon_stipple_round_trip"),
        |ctx| {
            glGetPolygonStipple(ctx, SCRATCH);
            assert!((0..128).all(|i| ctx.memory.read::<u8>(SCRATCH + i) == 0xff));
            let pat: Vec<u8> = (0..128u32).map(|i| (i * 7) as u8).collect();
            put(ctx, DATA, &pat);
            glPolygonStipple(ctx, DATA);
            glGetPolygonStipple(ctx, SCRATCH);
            assert!((0..128).all(|i| ctx.memory.read::<u8>(SCRATCH + i) == pat[i as usize]));
            glPixelStorei(ctx, 0x0d05, 8); // GL_PACK_ALIGNMENT
            glGetPolygonStipple(ctx, SCRATCH);
            for row in 0..32 {
                for b in 0..4 {
                    assert_eq!(
                        ctx.memory.read::<u8>(SCRATCH + row * 8 + b),
                        pat[(row * 4 + b) as usize]
                    );
                }
            }
            assert_eq!(err(ctx), GL_NO_ERROR);
        },
    );
}

/// 2.11 and table 6.7: a clip plane starts (0, 0, 0, 0) and is stored in eye coordinates,
/// (p1 p2 p3 p4) M^-1: the plane x = 0 given under a translation by (1, 0, 0) is x - 1 = 0 in
/// eye space. A plane past GL_CLIP_PLANE5 (GL_MAX_CLIP_PLANES is at least 6) is GL_INVALID_ENUM.
#[test]
fn clip_plane_in_eye_coordinates() {
    run(
        concat!(module_path!(), "::clip_plane_in_eye_coordinates"),
        |ctx| {
            glGetClipPlane(ctx, 0x3001, SCRATCH);
            assert_eq!(doubles(ctx, SCRATCH, 4), [0.; 4]);
            put(ctx, DATA, &[1.0f64, 2., 3., 4.]);
            glClipPlane(ctx, 0x3001, DATA);
            glGetClipPlane(ctx, 0x3001, SCRATCH);
            assert_eq!(doubles(ctx, SCRATCH, 4), [1., 2., 3., 4.]);
            glTranslatef(ctx, 1., 0., 0.);
            put(ctx, DATA, &[1.0f64, 0., 0., 0.]);
            glClipPlane(ctx, 0x3000, DATA);
            glGetClipPlane(ctx, 0x3000, SCRATCH);
            assert_eq!(doubles(ctx, SCRATCH, 4), [1., 0., 0., -1.]);
            assert_eq!(err(ctx), GL_NO_ERROR);
            glGetClipPlane(ctx, 0x3006, SCRATCH);
            assert_eq!(err(ctx), GL_INVALID_ENUM);
        },
    );
}

/// 2.10.4 and table 6.14: GL_TEXTURE_GEN_MODE starts GL_EYE_LINEAR; s's object and eye planes
/// start (1, 0, 0, 0), t's (0, 1, 0, 0), r's and q's zero. GL_SPHERE_MAP is for s and t only,
/// and a plane through glTexGeni GL_INVALID_ENUM. Eye planes are stored as clip planes are.
#[test]
fn tex_gen_state() {
    run(concat!(module_path!(), "::tex_gen_state"), |ctx| {
        const S: u32 = 0x2000;
        const T: u32 = 0x2001;
        const R: u32 = 0x2002;
        const MODE: u32 = 0x2500;
        const OBJECT: u32 = 0x2501;
        const EYE: u32 = 0x2502;
        glGetTexGendv(ctx, S, MODE, SCRATCH);
        assert_eq!(doubles(ctx, SCRATCH, 1), [0x2400 as f64]);
        glGetTexGendv(ctx, S, OBJECT, SCRATCH);
        assert_eq!(doubles(ctx, SCRATCH, 4), [1., 0., 0., 0.]);
        glGetTexGendv(ctx, T, EYE, SCRATCH);
        assert_eq!(doubles(ctx, SCRATCH, 4), [0., 1., 0., 0.]);
        glGetTexGendv(ctx, R, OBJECT, SCRATCH);
        assert_eq!(doubles(ctx, SCRATCH, 4), [0.; 4]);
        glTexGeni(ctx, S, MODE, 0x2402); // GL_SPHERE_MAP
        glGetTexGendv(ctx, S, MODE, SCRATCH);
        assert_eq!(doubles(ctx, SCRATCH, 1), [0x2402 as f64]);
        assert_eq!(err(ctx), GL_NO_ERROR);
        glTexGeni(ctx, R, MODE, 0x2402);
        assert_eq!(err(ctx), GL_INVALID_ENUM);
        glTexGeni(ctx, S, OBJECT, 1);
        assert_eq!(err(ctx), GL_INVALID_ENUM);
        glTranslatef(ctx, 1., 0., 0.);
        put(ctx, DATA, &[1.0f64, 0., 0., 0.]);
        glTexGendv(ctx, T, EYE, DATA);
        glGetTexGendv(ctx, T, EYE, SCRATCH);
        assert_eq!(doubles(ctx, SCRATCH, 4), [1., 0., 0., -1.]);
        glGetTexGendv(ctx, 0x2004, MODE, SCRATCH);
        assert_eq!(err(ctx), GL_INVALID_ENUM);
    });
}

/// 5.1 and table 6.24: a map starts with order 1, domain [0, 1] and its default value as its
/// one coefficient (GL_MAP2_COLOR_4 (1, 1, 1, 1), GL_MAP1_VERTEX_4 (0, 0, 0, 1)); glMap2d's
/// points come back by glGetMap; u1 == u2, an order outside 1..=GL_MAX_EVAL_ORDER, a stride
/// below the map's size are GL_INVALID_VALUE; another target or query GL_INVALID_ENUM. The
/// grid (glMapGrid) starts with 1 segment over [0, 1]; n < 1 is GL_INVALID_VALUE.
#[test]
fn evaluator_state() {
    run(concat!(module_path!(), "::evaluator_state"), |ctx| {
        const MAP1_VERTEX_4: u32 = 0x0d98;
        const MAP2_COLOR_4: u32 = 0x0db0;
        const MAP2_VERTEX_3: u32 = 0x0db7;
        const COEFF: u32 = 0x0a00;
        const ORDER: u32 = 0x0a01;
        const DOMAIN: u32 = 0x0a02;
        glGetMapiv(ctx, MAP1_VERTEX_4, ORDER, SCRATCH);
        assert_eq!(ctx.memory.read::<i32>(SCRATCH), 1);
        glGetMapfv(ctx, MAP1_VERTEX_4, DOMAIN, SCRATCH);
        assert_eq!(
            [
                ctx.memory.read::<f32>(SCRATCH),
                ctx.memory.read::<f32>(SCRATCH + 4)
            ],
            [0., 1.]
        );
        glGetMapdv(ctx, MAP1_VERTEX_4, COEFF, SCRATCH);
        assert_eq!(doubles(ctx, SCRATCH, 4), [0., 0., 0., 1.]);
        glGetMapdv(ctx, MAP2_COLOR_4, COEFF, SCRATCH);
        assert_eq!(doubles(ctx, SCRATCH, 4), [1.; 4]);

        // A 2x2 map2 of 3 values: u stride 3, v stride 6.
        let pts: Vec<f64> = (0..12).map(|i| i as f64).collect();
        put(ctx, DATA, &pts);
        glMap2d(ctx, MAP2_VERTEX_3, 0., 2., 3, 2, 0., 1., 6, 2, DATA);
        assert_eq!(err(ctx), GL_NO_ERROR);
        glGetMapdv(ctx, MAP2_VERTEX_3, ORDER, SCRATCH);
        assert_eq!(doubles(ctx, SCRATCH, 2), [2., 2.]);
        glGetMapdv(ctx, MAP2_VERTEX_3, DOMAIN, SCRATCH);
        assert_eq!(doubles(ctx, SCRATCH, 4), [0., 2., 0., 1.]);
        glGetMapdv(ctx, MAP2_VERTEX_3, COEFF, SCRATCH);
        assert_eq!(doubles(ctx, SCRATCH, 12), pts);
        glGetMapiv(ctx, MAP2_VERTEX_3, DOMAIN, SCRATCH);
        assert_eq!(ctx.memory.read::<i32>(SCRATCH + 4), 2);

        glMap2d(ctx, MAP2_VERTEX_3, 1., 1., 3, 2, 0., 1., 6, 2, DATA);
        assert_eq!(err(ctx), GL_INVALID_VALUE);
        glMap2d(ctx, MAP2_VERTEX_3, 0., 1., 3, 0, 0., 1., 6, 2, DATA);
        assert_eq!(err(ctx), GL_INVALID_VALUE);
        glMap2d(ctx, MAP2_VERTEX_3, 0., 1., 2, 2, 0., 1., 6, 2, DATA);
        assert_eq!(err(ctx), GL_INVALID_VALUE);
        glMap2d(ctx, MAP2_VERTEX_3, 0., 1., 3, 31, 0., 1., 6, 2, DATA);
        assert_eq!(err(ctx), GL_INVALID_VALUE);
        glMap2d(ctx, 0x0d97, 0., 1., 3, 2, 0., 1., 6, 2, DATA); // a map1 target
        assert_eq!(err(ctx), GL_INVALID_ENUM);
        glGetMapdv(ctx, MAP2_VERTEX_3, 0x0a03, SCRATCH);
        assert_eq!(err(ctx), GL_INVALID_ENUM);
        assert!(ints(ctx, 0x0d30, 1)[0] >= 8); // GL_MAX_EVAL_ORDER, at least 8

        assert_eq!(ints(ctx, 0x0dd1, 1), [1]); // GL_MAP1_GRID_SEGMENTS
        assert_eq!(floats(ctx, 0x0dd0, 2), [0., 1.]);
        glMapGrid1f(ctx, 4, 0.5, 2.);
        assert_eq!(ints(ctx, 0x0dd1, 1), [4]);
        assert_eq!(floats(ctx, 0x0dd0, 2), [0.5, 2.]);
        glMapGrid1f(ctx, 0, 0., 1.);
        assert_eq!(err(ctx), GL_INVALID_VALUE);
        glMapGrid2d(ctx, 3, 0., 1., 5, -1., 1.);
        assert_eq!(ints(ctx, 0x0dd3, 2), [3, 5]);
        assert_eq!(floats(ctx, 0x0dd2, 4), [0., 1., -1., 1.]);
        glMapGrid2d(ctx, 1, 0., 1., 0, 0., 1.);
        assert_eq!(err(ctx), GL_INVALID_VALUE);
    });
}

/// 5.1's Bernstein form: a quadratic with points 0, 1, 0 is 2t(1 - t), so 0.5 at the middle of
/// its domain whatever the domain; its derivative there 0, and 2 at t = 0 (in t; over a
/// domain of length 2, 1 in u).
#[test]
fn bernstein_evaluation() {
    let (b, d) = bernstein(2, 0.5);
    assert_eq!(b, [0.25, 0.5, 0.25]);
    assert_eq!(d, [-1., 0., 1.]);
    let m = Map {
        u: [0., 2.],
        v: [0., 1.],
        order: [3, 1],
        points: vec![0., 1., 0.],
    };
    let (v, du, _) = eval_map(&m, 1, 1., 0.);
    assert_eq!((v[0], du[0]), (0.5, 0.));
    let (v, du, _) = eval_map(&m, 1, 0., 0.);
    assert_eq!((v[0], du[0]), (0., 1.));
}

/// 5.1: with GL_MAP2_VERTEX_3 a bilinear patch over the viewport and GL_MAP2_COLOR_4 green,
/// glEvalMesh2(GL_FILL) and glEvalCoord2 between glBegin and glEnd draw it green; the current
/// color isn't changed by the evaluated one (Mesa: vbo_exec_EvalCoord2f restores it). A vertex
/// from GL_MAP1_VERTEX_3 (glEvalCoord1dv) takes the current color. Another mesh mode is
/// GL_INVALID_ENUM.
#[test]
fn evaluators_draw() {
    run(concat!(module_path!(), "::evaluators_draw"), |ctx| {
        const MAP1_VERTEX_3: u32 = 0x0d97;
        const MAP2_COLOR_4: u32 = 0x0db0;
        const MAP2_VERTEX_3: u32 = 0x0db7;
        // Corners (u, v) = (0, 0), (1, 0), (0, 1), (1, 1) at the viewport's corners.
        put(
            ctx,
            DATA,
            &[-1.0f64, -1., 0., 1., -1., 0., -1., 1., 0., 1., 1., 0.],
        );
        glMap2d(ctx, MAP2_VERTEX_3, 0., 1., 3, 2, 0., 1., 6, 2, DATA);
        put(ctx, DATA + 0x100, &[0.0f64, 1., 0., 1.]);
        glMap2d(ctx, MAP2_COLOR_4, 0., 1., 4, 1, 0., 1., 4, 1, DATA + 0x100);
        glEnable(ctx, MAP2_VERTEX_3);
        glEnable(ctx, MAP2_COLOR_4);
        glColor4f(ctx, 1., 0., 0., 1.);
        clear_black(ctx);
        glMapGrid2d(ctx, 1, 0., 1., 1, 0., 1.);
        glEvalMesh2(ctx, 0x1b02, 0, 1, 0, 1); // GL_FILL
        assert_eq!(center(), [0, 255, 0, 255]);
        assert_eq!(floats(ctx, 0x0b00, 4), [1., 0., 0., 1.]); // GL_CURRENT_COLOR

        clear_black(ctx);
        glBegin(ctx, GL_QUADS);
        glEvalCoord2f(ctx, 0., 0.);
        glEvalCoord2f(ctx, 1., 0.);
        put(ctx, SCRATCH, &[1.0f64, 1.]);
        glEvalCoord2dv(ctx, SCRATCH);
        glEvalCoord2f(ctx, 0., 1.);
        glEnd(ctx);
        assert_eq!(center(), [0, 255, 0, 255]);
        assert_eq!(err(ctx), GL_NO_ERROR);

        // A map1 line from (-1, -1) to (3, -1): two of a triangle's vertices.
        put(ctx, DATA, &[-1.0f64, -1., 0., 3., -1., 0.]);
        glMap1d(ctx, MAP1_VERTEX_3, 0., 1., 3, 2, DATA);
        glEnable(ctx, MAP1_VERTEX_3);
        clear_black(ctx);
        glBegin(ctx, GL_TRIANGLES);
        put(ctx, SCRATCH, &[0.0f64]);
        glEvalCoord1dv(ctx, SCRATCH);
        put(ctx, SCRATCH, &[1.0f64]);
        glEvalCoord1dv(ctx, SCRATCH);
        glVertex2f(ctx, -1., 3.);
        glEnd(ctx);
        assert_eq!(center(), [255, 0, 0, 255]);

        glEvalMesh2(ctx, 0x1234, 0, 1, 0, 1);
        assert_eq!(err(ctx), GL_INVALID_ENUM);
    });
}

/// 5.2: glRenderMode starts in GL_RENDER and returns 0 leaving it; GL_SELECT without
/// glSelectBuffer, and glRenderMode between glBegin and glEnd, are GL_INVALID_OPERATION, an
/// unknown mode GL_INVALID_ENUM. The name stack commands are ignored outside GL_SELECT (Mesa:
/// main/feedback.c); in it a pop of the empty stack is GL_STACK_UNDERFLOW and a load into it
/// GL_INVALID_OPERATION. glPassThrough is ignored outside GL_FEEDBACK (5.3).
#[test]
fn render_mode_and_name_stack() {
    run(
        concat!(module_path!(), "::render_mode_and_name_stack"),
        |ctx| {
            const GL_RENDER: u32 = 0x1c00;
            const GL_SELECT: u32 = 0x1c02;
            const DEPTH: u32 = 0x0d70;
            assert_eq!(ints(ctx, 0x0c40, 1), [GL_RENDER as i32]);
            glInitNames(ctx);
            glPopName(ctx);
            glPassThrough(ctx, 1.);
            assert_eq!(err(ctx), GL_NO_ERROR);
            assert_eq!(glRenderMode(ctx, GL_RENDER), 0);
            assert_eq!(glRenderMode(ctx, GL_SELECT), 0);
            assert_eq!(err(ctx), GL_INVALID_OPERATION);
            assert_eq!(ints(ctx, 0x0c40, 1), [GL_RENDER as i32]);
            glSelectBuffer(ctx, 64, SCRATCH + 0x100);
            glRenderMode(ctx, GL_SELECT);
            assert_eq!(ints(ctx, 0x0c40, 1), [GL_SELECT as i32]);
            glInitNames(ctx);
            glPopName(ctx);
            assert_eq!(err(ctx), GL_STACK_UNDERFLOW);
            glLoadName(ctx, 3);
            assert_eq!(err(ctx), GL_INVALID_OPERATION);
            glPushName(ctx, 5);
            assert_eq!(ints(ctx, DEPTH, 1), [1]);
            glPopName(ctx);
            assert_eq!(ints(ctx, DEPTH, 1), [0]);
            glPushName(ctx, 5);
            glInitNames(ctx);
            assert_eq!(ints(ctx, DEPTH, 1), [0]);
            assert_eq!(err(ctx), GL_NO_ERROR);
            glBegin(ctx, GL_TRIANGLES);
            assert_eq!(glRenderMode(ctx, GL_RENDER), 0);
            glEnd(ctx);
            assert_eq!(err(ctx), GL_INVALID_OPERATION);
            glRenderMode(ctx, GL_RENDER);
            assert_eq!(ints(ctx, 0x0c40, 1), [GL_RENDER as i32]);
            glRenderMode(ctx, 0x1234);
            assert_eq!(err(ctx), GL_INVALID_ENUM);
        },
    );
}

/// 2.8, table 6.6: GL_INDEX_ARRAY_TYPE starts GL_FLOAT, its stride 0; glIndexPointer refuses
/// another type (GL_INVALID_ENUM) and a negative stride (GL_INVALID_VALUE).
/// glInterleavedArrays (table 2.5) enables the arrays of its format and disables the others:
/// GL_C4UB_V2F draws its colors.
#[test]
fn index_pointer_and_interleaved_arrays() {
    run(
        concat!(module_path!(), "::index_pointer_and_interleaved_arrays"),
        |ctx| {
            assert_eq!(ints(ctx, 0x8085, 1), [GL_FLOAT as i32]);
            assert_eq!(ints(ctx, 0x8086, 1), [0]);
            glIndexPointer(ctx, GL_SHORT, 6, DATA);
            assert_eq!(ints(ctx, 0x8085, 1), [GL_SHORT as i32]);
            assert_eq!(ints(ctx, 0x8086, 1), [6]);
            glIndexPointer(ctx, 0x1234, 0, DATA);
            assert_eq!(err(ctx), GL_INVALID_ENUM);
            glIndexPointer(ctx, GL_FLOAT, -1, DATA);
            assert_eq!(err(ctx), GL_INVALID_VALUE);

            // GL_C4UB_V2F: 4 color bytes then 2 floats, 12 bytes a vertex.
            for (i, (x, y)) in [(-1.0f32, -1.0f32), (3., -1.), (-1., 3.)]
                .iter()
                .enumerate()
            {
                let at = DATA + 12 * i as u32;
                put(ctx, at, &[0u8, 255, 0, 255]);
                put(ctx, at + 4, &[*x, *y]);
            }
            glEnableClientState(ctx, 0x8078); // GL_TEXTURE_COORD_ARRAY, disabled by the format
            glInterleavedArrays(ctx, 0x2a22, 0, DATA);
            assert!(glIsEnabled(ctx, 0x8074) != 0); // GL_VERTEX_ARRAY
            assert!(glIsEnabled(ctx, 0x8076) != 0); // GL_COLOR_ARRAY
            assert!(glIsEnabled(ctx, 0x8078) == 0);
            clear_black(ctx);
            glDrawArrays(ctx, GL_TRIANGLES, 0, 3);
            assert_eq!(center(), [0, 255, 0, 255]);
            assert_eq!(err(ctx), GL_NO_ERROR);
            glInterleavedArrays(ctx, 0x1234, 0, DATA);
            assert_eq!(err(ctx), GL_INVALID_ENUM);
            glInterleavedArrays(ctx, 0x2a20, -4, DATA);
            assert_eq!(err(ctx), GL_INVALID_VALUE);
        },
    );
}

/// 3.8.8: textures are resident, so glAreTexturesResident answers GL_TRUE and leaves
/// `residences` alone; a name that is no texture is GL_INVALID_VALUE (and GL_FALSE), as is a
/// negative n, for glPrioritizeTextures too.
#[test]
fn texture_residency_and_priorities() {
    run(
        concat!(module_path!(), "::texture_residency_and_priorities"),
        |ctx| {
            glBindTexture(ctx, GL_TEXTURE_2D, 3);
            put(ctx, DATA, &[3u32, 9]);
            ctx.memory.write::<u8>(SCRATCH, 0x55);
            assert_eq!(glAreTexturesResident(ctx, 1, DATA, SCRATCH), 1);
            assert_eq!(ctx.memory.read::<u8>(SCRATCH), 0x55);
            assert_eq!(err(ctx), GL_NO_ERROR);
            assert_eq!(glAreTexturesResident(ctx, 2, DATA, SCRATCH), 0);
            assert_eq!(err(ctx), GL_INVALID_VALUE);
            assert_eq!(glAreTexturesResident(ctx, -1, DATA, SCRATCH), 0);
            assert_eq!(err(ctx), GL_INVALID_VALUE);
            put(ctx, DATA + 0x10, &[0.5f32]);
            glPrioritizeTextures(ctx, 1, DATA, DATA + 0x10);
            assert_eq!(err(ctx), GL_NO_ERROR);
            glPrioritizeTextures(ctx, -1, DATA, DATA + 0x10);
            assert_eq!(err(ctx), GL_INVALID_VALUE);
        },
    );
}

/// glCullFace (3.5.1, table 6.12): GL_CULL_FACE_MODE starts GL_BACK; another mode than
/// GL_FRONT, GL_BACK, GL_FRONT_AND_BACK is GL_INVALID_ENUM. glFogiv (3.9, table 6.8): an
/// integer fog color maps [-2^31, 2^31 - 1] to [-1, 1] (table 2.6); GL_FOG_MODE starts GL_EXP;
/// an unknown mode is GL_INVALID_ENUM.
#[test]
fn cull_face_and_fogiv() {
    run(concat!(module_path!(), "::cull_face_and_fogiv"), |ctx| {
        assert_eq!(ints(ctx, 0x0b45, 1), [0x0405]);
        glCullFace(ctx, 0x0404);
        assert_eq!(ints(ctx, 0x0b45, 1), [0x0404]);
        glCullFace(ctx, 0x1234);
        assert_eq!(err(ctx), GL_INVALID_ENUM);
        assert_eq!(ints(ctx, 0x0b45, 1), [0x0404]);

        assert_eq!(ints(ctx, 0x0b65, 1), [0x0800]); // GL_FOG_MODE: GL_EXP
        put(ctx, DATA, &[0x0801i32]); // GL_EXP2
        glFogiv(ctx, 0x0b65, DATA);
        assert_eq!(ints(ctx, 0x0b65, 1), [0x0801]);
        put(ctx, DATA, &[i32::MAX, 0, i32::MAX, 0]);
        glFogiv(ctx, 0x0b66, DATA);
        assert_eq!(floats(ctx, 0x0b66, 4), [1., 0., 1., 0.]);
        put(ctx, DATA, &[5i32]);
        glFogiv(ctx, 0x0b63, DATA); // GL_FOG_START
        assert_eq!(floats(ctx, 0x0b63, 1), [5.]);
        assert_eq!(err(ctx), GL_NO_ERROR);
        put(ctx, DATA, &[0x1234i32]);
        glFogiv(ctx, 0x0b65, DATA);
        assert_eq!(err(ctx), GL_INVALID_ENUM);
    });
}

/// glTexImage1D (3.8.1): a target other than GL_TEXTURE_1D/GL_PROXY_TEXTURE_1D is
/// GL_INVALID_ENUM; a negative level, a border other than 0 or 1, a width other than
/// 2^n + 2 * border GL_INVALID_VALUE (1D textures themselves are a registered gap).
/// glTexParameteriv sets a one-value parameter as glTexParameteri does.
/// glLineStipple (3.4.2, table 6.11): GL_LINE_STIPPLE_REPEAT starts 1 and is clamped to
/// [1, 256]; GL_LINE_STIPPLE_PATTERN starts all ones.
/// glTexGeni's refusals are in tex_gen_state.
#[test]
fn tex_image_1d_tex_parameteriv_line_stipple() {
    run(
        concat!(
            module_path!(),
            "::tex_image_1d_tex_parameteriv_line_stipple"
        ),
        |ctx| {
            const GL_TEXTURE_1D: u32 = 0x0de0;
            const GL_RGBA: u32 = 0x1908;
            const GL_UNSIGNED_BYTE: u32 = 0x1401;
            glTexImage1D(
                ctx,
                GL_TEXTURE_1D,
                0,
                4,
                4,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                DATA,
            );
            assert_eq!(err(ctx), GL_NO_ERROR);
            glTexImage1D(
                ctx,
                GL_TEXTURE_2D,
                0,
                4,
                4,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                DATA,
            );
            assert_eq!(err(ctx), GL_INVALID_ENUM);
            glTexImage1D(
                ctx,
                GL_TEXTURE_1D,
                -1,
                4,
                4,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                DATA,
            );
            assert_eq!(err(ctx), GL_INVALID_VALUE);
            glTexImage1D(
                ctx,
                GL_TEXTURE_1D,
                0,
                4,
                3,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                DATA,
            );
            assert_eq!(err(ctx), GL_INVALID_VALUE);
            glTexImage1D(
                ctx,
                GL_TEXTURE_1D,
                0,
                4,
                6,
                1,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                DATA,
            );
            assert_eq!(err(ctx), GL_NO_ERROR);
            glTexImage1D(
                ctx,
                GL_TEXTURE_1D,
                0,
                4,
                4,
                2,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                DATA,
            );
            assert_eq!(err(ctx), GL_INVALID_VALUE);

            glBindTexture(ctx, GL_TEXTURE_2D, 1);
            put(ctx, DATA, &[0x2600i32]); // GL_NEAREST
            glTexParameteriv(ctx, GL_TEXTURE_2D, 0x2800, DATA); // GL_TEXTURE_MAG_FILTER
            put(ctx, DATA, &[0i32, 0, 0, 0]);
            glTexParameteriv(ctx, GL_TEXTURE_2D, 0x1004, DATA); // GL_TEXTURE_BORDER_COLOR
            assert_eq!(err(ctx), GL_NO_ERROR);

            assert_eq!(ints(ctx, 0x0b26, 1), [1]);
            assert_eq!(ints(ctx, 0x0b25, 1), [0xffff]);
            glLineStipple(ctx, 0, 0x0f0f);
            assert_eq!(ints(ctx, 0x0b26, 1), [1]);
            assert_eq!(ints(ctx, 0x0b25, 1), [0x0f0f]);
            glLineStipple(ctx, 300, 0x1234);
            assert_eq!(ints(ctx, 0x0b26, 1), [256]);
            assert_eq!(err(ctx), GL_NO_ERROR);
        },
    );
}

/// Review round 1 of top20gl1 (issue-free: found before merge): the attribute stack carries
/// legacy.rs's state, GL_SELECT draws nothing, and guest values can't overflow the map and
/// glTexImage1D arithmetic.
mod review1 {
    use super::*;

    /// 6.1.12 / table 6.11: GL_LINE_STIPPLE_PATTERN and _REPEAT are LINE_BIT state;
    /// table 6.12: the clip planes are TRANSFORM_BIT state; table 6.25 (GL_MAP*, grids) EVAL_BIT.
    #[test]
    fn push_pop_attrib_restores_legacy_state() {
        run(
            concat!(module_path!(), "::push_pop_attrib_restores_legacy_state"),
            |ctx| {
                const LINE_BIT: u32 = 0x4;
                const TRANSFORM_BIT: u32 = 0x1000;
                const PATTERN: u32 = 0x0b25;
                const REPEAT: u32 = 0x0b26;
                const CLIP_PLANE0: u32 = 0x3000;
                glLineStipple(ctx, 3, 0xf0f0);
                glPushAttrib(ctx, LINE_BIT);
                glLineStipple(ctx, 1, 0x00ff);
                assert_eq!(ints(ctx, PATTERN, 1), [0x00ff]);
                glPopAttrib(ctx);
                assert_eq!(ints(ctx, PATTERN, 1), [0xf0f0]);
                assert_eq!(ints(ctx, REPEAT, 1), [3]);
                // A group not pushed isn't restored.
                glPushAttrib(ctx, TRANSFORM_BIT);
                glLineStipple(ctx, 2, 0x1234);
                put(ctx, DATA, &[1f64, 0., 0., 0.]);
                glClipPlane(ctx, CLIP_PLANE0, DATA);
                glPopAttrib(ctx);
                assert_eq!(ints(ctx, PATTERN, 1), [0x1234]);
                glGetClipPlane(ctx, CLIP_PLANE0, SCRATCH);
                assert_eq!(doubles(ctx, SCRATCH, 4), [0., 0., 0., 0.]);
                assert_eq!(err(ctx), GL_NO_ERROR);
            },
        );
    }

    /// 5.2: in selection mode "no fragments are rendered into the framebuffer".
    #[test]
    fn select_mode_draws_nothing() {
        run(
            concat!(module_path!(), "::select_mode_draws_nothing"),
            |ctx| {
                const GL_RENDER: u32 = 0x1c00;
                const GL_SELECT: u32 = 0x1c02;
                clear_black(ctx);
                glSelectBuffer(ctx, 64, SCRATCH + 0x100);
                glRenderMode(ctx, GL_SELECT);
                glColor3f(ctx, 1., 1., 1.);
                glBegin(ctx, GL_QUADS);
                for (x, y) in [(-1f32, -1f32), (1., -1.), (1., 1.), (-1., 1.)] {
                    glVertex2f(ctx, x, y);
                }
                glEnd(ctx);
                assert_eq!(center(), [0, 0, 0, 255], "nothing drawn in GL_SELECT");
                // Nor cleared (Mesa: main/clear.c _mesa_Clear).
                glClearColor(ctx, 0., 0., 1., 1.);
                glClear(ctx, GL_COLOR_BUFFER_BIT);
                assert_eq!(center(), [0, 0, 0, 255], "no clear in GL_SELECT");
                glRenderMode(ctx, GL_RENDER);
                glBegin(ctx, GL_QUADS);
                for (x, y) in [(-1f32, -1f32), (1., -1.), (1., 1.), (-1., 1.)] {
                    glVertex2f(ctx, x, y);
                }
                glEnd(ctx);
                assert_eq!(center(), [255, 255, 255, 255], "GL_RENDER draws again");
            },
        );
    }

    /// Guest strides and borders at the i32 extremes: errors or reads, never an overflow panic.
    #[test]
    fn extreme_strides_and_borders_do_not_overflow() {
        run(
            concat!(
                module_path!(),
                "::extreme_strides_and_borders_do_not_overflow"
            ),
            |ctx| {
                const GL_MAP2_VERTEX_3: u32 = 0x0db7;
                const GL_TEXTURE_1D: u32 = 0x0de0;
                const GL_RGBA: u32 = 0x1908;
                const GL_UNSIGNED_BYTE: u32 = 0x1401;
                glMap2f(
                    ctx,
                    GL_MAP2_VERTEX_3,
                    0.,
                    1.,
                    i32::MAX,
                    8,
                    0.,
                    1.,
                    i32::MAX,
                    8,
                    DATA,
                );
                assert_eq!(err(ctx), GL_NO_ERROR);
                glTexImage1D(
                    ctx,
                    GL_TEXTURE_1D,
                    0,
                    GL_RGBA as i32,
                    4,
                    i32::MAX,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    0,
                );
                assert_eq!(err(ctx), GL_INVALID_VALUE);
            },
        );
    }

    /// On the compatibility front (gl/), glTexGeniv reaches its texgen state as glTexGeni,
    /// glTexGenf and glTexGenfv do (it forwarded before legacy.rs; review round 1).
    #[test]
    fn tex_gen_iv_forwards_to_the_compat_front() {
        crate::test_util::in_own_process(
            concat!(module_path!(), "::tex_gen_iv_forwards_to_the_compat_front"),
            || {
                const GL_S: u32 = 0x2000;
                const GL_TEXTURE_GEN_MODE: u32 = 0x2500;
                const GL_SPHERE_MAP: i32 = 0x2402;
                let mut ctx = crate::test_util::context();
                crate::gl::create(64, 64);
                crate::gl::make_current(true);
                assert!(crate::gl::active());
                ctx.memory.write::<i32>(SCRATCH, GL_SPHERE_MAP);
                glTexGeniv(&mut ctx, GL_S, GL_TEXTURE_GEN_MODE, SCRATCH);
                assert_eq!(
                    crate::gl::with(|f| f.st.units[0].texgen[0].mode),
                    Some(GL_SPHERE_MAP as u32)
                );
            },
        );
    }
}

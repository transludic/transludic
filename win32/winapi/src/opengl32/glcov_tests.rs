//! The GL 1.x front's command rules and immediate-mode variants on a real GLES 3 context (EGL
//! surfaceless; skipped without one). Expected values come from the GL 1.1 specification (the
//! section is cited at each check) and piglit's tests of the same rules (tests/spec/gl-1.0:
//! beginend-coverage, dlist-*), never from this implementation's output. Each test runs in a
//! process of its own (setup).

use super::front::{GL, Gl};
use super::render::Renderer;
use super::*;

const SCRATCH: u32 = 0x4000;
const GL_NO_ERROR: u32 = 0;
const GL_INVALID_ENUM: u32 = 0x0500;
const GL_INVALID_VALUE: u32 = 0x0501;
const GL_INVALID_OPERATION: u32 = 0x0502;
const GL_STACK_OVERFLOW: u32 = 0x0503;
const GL_STACK_UNDERFLOW: u32 = 0x0504;
const GL_COMPILE: u32 = 0x1300;
const GL_COMPILE_AND_EXECUTE: u32 = 0x1301;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_TRIANGLES: u32 = 4;
const GL_QUADS: u32 = 7;
const GL_CURRENT_COLOR: u32 = 0x0b00;
const GL_CURRENT_INDEX: u32 = 0x0b01;
const GL_CURRENT_NORMAL: u32 = 0x0b02;
const GL_CURRENT_TEXTURE_COORDS: u32 = 0x0b03;
const GL_EDGE_FLAG: u32 = 0x0b43;
const GL_MATRIX_MODE: u32 = 0x0ba0;
const GL_MODELVIEW_STACK_DEPTH: u32 = 0x0ba3;
const GL_PROJECTION_STACK_DEPTH: u32 = 0x0ba4;
const GL_MODELVIEW_MATRIX: u32 = 0x0ba6;
const GL_PROJECTION_MATRIX: u32 = 0x0ba7;
const GL_MAX_MODELVIEW_STACK_DEPTH: u32 = 0x0d36;
const GL_LIST_MODE: u32 = 0x0b30;
const GL_MAX_LIST_NESTING: u32 = 0x0b31;
const GL_LIST_BASE: u32 = 0x0b32;
const GL_LIST_INDEX: u32 = 0x0b33;
const GL_MODELVIEW: u32 = 0x1700;
const GL_PROJECTION: u32 = 0x1701;

/// A test's GL front, renderer and guest context, all its own: each test runs in its own process
/// (in_own_process), so no state carries from one test to another whatever the order or the
/// thread count (issue 1182: pixel_formats failed alone, the kernel32 state another test had
/// made; contexts_and_share_groups failed after other tests' contexts). kernel32's state
/// (SetLastError) and process heap are made here, as the other tests of global state do.
fn setup() -> Option<Context> {
    crate::kernel32::init_state(0, 0..0);
    let glc = match super::egl::create() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("no EGL context, skipped: {e}");
            return None;
        }
    };
    let r = Renderer::new(glc, 64, 64).ok()?;
    GL.with_borrow_mut(|g| *g = Some(Gl::new(r)));
    // Guest memory with a process heap past the scratch space (a window's DC allocates its
    // pixels there).
    let ctx = crate::test_util::context_with(0x10_0000);
    crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x2_0000, 0xc_0000);
    Some(ctx)
}

/// A DC for wglCreateContext/wglMakeCurrent (gdi32's, with a pixel format: they refuse other
/// handles, and a DC without one, as Wine's).
fn memory_dc(ctx: &mut Context) -> u32 {
    let dc = bare_dc(ctx);
    assert!(wglSetPixelFormat(ctx, dc, 1, 0));
    dc
}

/// A memory DC with no pixel format yet.
fn bare_dc(ctx: &mut Context) -> u32 {
    crate::gdi32::CreateCompatibleDC(ctx, crate::gdi32::HDC::null()).to_raw()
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

fn color(ctx: &mut Context) -> Vec<f32> {
    floats(ctx, GL_CURRENT_COLOR, 4)
}

fn close(a: &[f32], b: &[f32]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
}

/// The center pixel after drawing what's pending.
fn center() -> [u8; 4] {
    let mut px = [0u8; 4];
    super::front::GL.with_borrow_mut(|g| {
        let g = g.as_mut().unwrap();
        g.flush();
        g.r.read_rect(32, 32, 1, 1, &mut px)
    });
    px
}

fn clear(ctx: &mut Context, c: [f32; 4]) {
    glClearColor(ctx, c[0], c[1], c[2], c[3]);
    glClear(ctx, GL_COLOR_BUFFER_BIT);
}

fn put<T: Copy>(ctx: &mut Context, at: u32, v: &[T])
where
    T: zerocopy::IntoBytes + zerocopy::Immutable,
{
    let size = std::mem::size_of::<T>() as u32;
    for (i, x) in v.iter().enumerate() {
        ctx.memory.write::<T>(at + size * i as u32, *x);
    }
}

/// GL 1.1 spec table 2.6: a signed type's most positive value is 1.0 and its most negative
/// -1.0; an unsigned type's maximum 1.0 and 0 0.0. Color3 sets alpha 1 (2.7).
#[test]
fn color_variants_convert_by_table_2_6() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::color_variants_convert_by_table_2_6"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            let p = SCRATCH + 0x100;
            let one = [1., 1., 1., 1.];
            let minus = [-1., -1., -1., -1.];
            // Signed types: max and min.
            glColor4b(ctx, 127, 127, 127, 127);
            assert!(close(&color(ctx), &one));
            glColor4b(
                ctx,
                -128i32 as u32,
                -128i32 as u32,
                -128i32 as u32,
                -128i32 as u32,
            );
            assert!(close(&color(ctx), &minus), "{:?}", color(ctx));
            glColor3b(ctx, -128i32 as u32, 127, -128i32 as u32);
            assert!(close(&color(ctx), &[-1., 1., -1., 1.]));
            glColor4s(ctx, 32767, 0x8000, 32767, 0x8000);
            assert!(close(&color(ctx), &[1., -1., 1., -1.]));
            glColor3s(ctx, 0x8000, 32767, 32767);
            assert!(close(&color(ctx), &[-1., 1., 1., 1.]));
            glColor4i(
                ctx,
                i32::MAX as u32,
                i32::MIN as u32,
                i32::MAX as u32,
                i32::MAX as u32,
            );
            assert!(close(&color(ctx), &[1., -1., 1., 1.]));
            glColor3i(ctx, i32::MIN as u32, i32::MIN as u32, i32::MAX as u32);
            assert!(close(&color(ctx), &[-1., -1., 1., 1.]));
            // Unsigned types: max and zero.
            glColor4ub(ctx, 255, 0, 255, 0);
            assert!(close(&color(ctx), &[1., 0., 1., 0.]));
            glColor3ub(ctx, 0, 255, 0);
            assert!(close(&color(ctx), &[0., 1., 0., 1.]));
            glColor4us(ctx, 0xffff, 0, 0, 0xffff);
            assert!(close(&color(ctx), &[1., 0., 0., 1.]));
            glColor3us(ctx, 0, 0, 0xffff);
            assert!(close(&color(ctx), &[0., 0., 1., 1.]));
            glColor4ui(ctx, u32::MAX, 0, u32::MAX, 0);
            assert!(close(&color(ctx), &[1., 0., 1., 0.]));
            glColor3ui(ctx, 0, u32::MAX, 0);
            assert!(close(&color(ctx), &[0., 1., 0., 1.]));
            // Floating point: as given, not clamped (clamping is at rasterization, 2.13.9).
            glColor4d(ctx, 0.25, 0.5, -0.75, 2.0);
            assert!(close(&color(ctx), &[0.25, 0.5, -0.75, 2.]));
            glColor3d(ctx, 0.125, 0.25, 0.5);
            assert!(close(&color(ctx), &[0.125, 0.25, 0.5, 1.]));
            glColor4f(ctx, 0.5, 0.25, 0.125, 0.75);
            assert!(close(&color(ctx), &[0.5, 0.25, 0.125, 0.75]));
            glColor3f(ctx, 0.75, 0.5, 0.25);
            assert!(close(&color(ctx), &[0.75, 0.5, 0.25, 1.]));
            // The pointer forms read the components in order.
            put::<i8>(ctx, p, &[127, -128, 127, -128]);
            glColor4bv(ctx, p);
            assert!(close(&color(ctx), &[1., -1., 1., -1.]));
            glColor3bv(ctx, p);
            assert!(close(&color(ctx), &[1., -1., 1., 1.]));
            put::<u8>(ctx, p, &[0, 255, 255, 0]);
            glColor4ubv(ctx, p);
            assert!(close(&color(ctx), &[0., 1., 1., 0.]));
            glColor3ubv(ctx, p);
            assert!(close(&color(ctx), &[0., 1., 1., 1.]));
            put::<i16>(ctx, p, &[-32768, 32767, -32768, 32767]);
            glColor4sv(ctx, p);
            assert!(close(&color(ctx), &[-1., 1., -1., 1.]));
            glColor3sv(ctx, p);
            assert!(close(&color(ctx), &[-1., 1., -1., 1.]));
            put::<u16>(ctx, p, &[65535, 0, 0, 65535]);
            glColor4usv(ctx, p);
            assert!(close(&color(ctx), &[1., 0., 0., 1.]));
            glColor3usv(ctx, p);
            assert!(close(&color(ctx), &[1., 0., 0., 1.]));
            put::<i32>(ctx, p, &[i32::MIN, i32::MAX, i32::MAX, i32::MIN]);
            glColor4iv(ctx, p);
            assert!(close(&color(ctx), &[-1., 1., 1., -1.]));
            glColor3iv(ctx, p);
            assert!(close(&color(ctx), &[-1., 1., 1., 1.]));
            put::<u32>(ctx, p, &[0, u32::MAX, 0, u32::MAX]);
            glColor4uiv(ctx, p);
            assert!(close(&color(ctx), &[0., 1., 0., 1.]));
            glColor3uiv(ctx, p);
            assert!(close(&color(ctx), &[0., 1., 0., 1.]));
            put::<f32>(ctx, p, &[0.5, 0.25, 0.125, 0.0625]);
            glColor4fv(ctx, p);
            assert!(close(&color(ctx), &[0.5, 0.25, 0.125, 0.0625]));
            glColor3fv(ctx, p);
            assert!(close(&color(ctx), &[0.5, 0.25, 0.125, 1.]));
            put::<f64>(ctx, p, &[0.0625, 0.125, 0.25, 0.5]);
            glColor4dv(ctx, p);
            assert!(close(&color(ctx), &[0.0625, 0.125, 0.25, 0.5]));
            glColor3dv(ctx, p);
            assert!(close(&color(ctx), &[0.0625, 0.125, 0.25, 1.]));
            // glGetIntegerv maps color components [-1, 1] onto the integer range (6.1.2).
            glColor4f(ctx, 1., 0., 1., 0.);
            assert_eq!(ints(ctx, GL_CURRENT_COLOR, 4), [i32::MAX, 0, i32::MAX, 0]);
            // The drawn color is the current one.
            clear(ctx, [0., 0., 0., 0.]);
            glColor3ub(ctx, 255, 0, 255);
            glBegin(ctx, GL_QUADS);
            for (x, y) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
                glVertex2f(ctx, x, y);
            }
            glEnd(ctx);
            assert_eq!(center(), [255, 0, 255, 255]);
        },
    );
}

/// 2.7: every glVertex form gives a vertex (Vertex2 z = 0, w = 1; Vertex3 w = 1); integer
/// coordinates aren't normalized. Each form draws a quad over the viewport (an orthographic
/// projection of [0, 2] x [0, 2] puts integer corners at the window's corners).
#[test]
fn vertex_variants_draw() {
    crate::test_util::in_own_process(concat!(module_path!(), "::vertex_variants_draw"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let p = SCRATCH + 0x100;
        glMatrixMode(ctx, GL_PROJECTION);
        glLoadIdentity(ctx);
        glOrtho(ctx, 0., 2., 0., 2., -1., 1.);
        glMatrixMode(ctx, GL_MODELVIEW);
        let corners = [(0i32, 0i32), (2, 0), (2, 2), (0, 2)];
        type Draw = fn(&mut Context, i32, i32, u32);
        let forms: Vec<(&str, Draw)> = vec![
            ("2d", |c, x, y, _| glVertex2d(c, x as f64, y as f64)),
            ("2f", |c, x, y, _| glVertex2f(c, x as f32, y as f32)),
            ("2i", |c, x, y, _| glVertex2i(c, x as u32, y as u32)),
            ("2s", |c, x, y, _| glVertex2s(c, x as u32, y as u32)),
            ("3d", |c, x, y, _| glVertex3d(c, x as f64, y as f64, 0.)),
            ("3f", |c, x, y, _| glVertex3f(c, x as f32, y as f32, 0.)),
            ("3i", |c, x, y, _| glVertex3i(c, x as u32, y as u32, 0)),
            ("3s", |c, x, y, _| glVertex3s(c, x as u32, y as u32, 0)),
            // w = 2 with doubled coordinates: the same point after the perspective division (2.10).
            ("4d", |c, x, y, _| {
                glVertex4d(c, 2. * x as f64, 2. * y as f64, 0., 2.)
            }),
            ("4f", |c, x, y, _| glVertex4f(c, x as f32, y as f32, 0., 1.)),
            ("4i", |c, x, y, _| {
                glVertex4i(c, 2 * x as u32, 2 * y as u32, 0, 2)
            }),
            ("4s", |c, x, y, _| glVertex4s(c, x as u32, y as u32, 0, 1)),
            ("2dv", |c, x, y, p| {
                put::<f64>(c, p, &[x as f64, y as f64]);
                glVertex2dv(c, p)
            }),
            ("2fv", |c, x, y, p| {
                put::<f32>(c, p, &[x as f32, y as f32]);
                glVertex2fv(c, p)
            }),
            ("2iv", |c, x, y, p| {
                put::<i32>(c, p, &[x, y]);
                glVertex2iv(c, p)
            }),
            ("2sv", |c, x, y, p| {
                put::<i16>(c, p, &[x as i16, y as i16]);
                glVertex2sv(c, p)
            }),
            ("3dv", |c, x, y, p| {
                put::<f64>(c, p, &[x as f64, y as f64, 0.]);
                glVertex3dv(c, p)
            }),
            ("3fv", |c, x, y, p| {
                put::<f32>(c, p, &[x as f32, y as f32, 0.]);
                glVertex3fv(c, p)
            }),
            ("3iv", |c, x, y, p| {
                put::<i32>(c, p, &[x, y, 0]);
                glVertex3iv(c, p)
            }),
            ("3sv", |c, x, y, p| {
                put::<i16>(c, p, &[x as i16, y as i16, 0]);
                glVertex3sv(c, p)
            }),
            ("4dv", |c, x, y, p| {
                put::<f64>(c, p, &[x as f64, y as f64, 0., 1.]);
                glVertex4dv(c, p)
            }),
            ("4fv", |c, x, y, p| {
                put::<f32>(c, p, &[2. * x as f32, 2. * y as f32, 0., 2.]);
                glVertex4fv(c, p)
            }),
            ("4iv", |c, x, y, p| {
                put::<i32>(c, p, &[x, y, 0, 1]);
                glVertex4iv(c, p)
            }),
            ("4sv", |c, x, y, p| {
                put::<i16>(c, p, &[x as i16, y as i16, 0, 1]);
                glVertex4sv(c, p)
            }),
        ];
        for (name, form) in forms {
            clear(ctx, [0., 0., 0., 0.]);
            glColor3f(ctx, 1., 1., 1.);
            glBegin(ctx, GL_QUADS);
            for &(x, y) in &corners {
                form(ctx, x, y, p);
            }
            glEnd(ctx);
            assert_eq!(center(), [255; 4], "glVertex{name}");
            // A quad over the right half only: the center column's left neighbour stays clear.
            clear(ctx, [0., 0., 0., 0.]);
            glBegin(ctx, GL_QUADS);
            for &(x, y) in &[(1, 0), (2, 0), (2, 2), (1, 2)] {
                form(ctx, x, y, p);
            }
            glEnd(ctx);
            let mut px = [0u8; 4];
            GL.with_borrow_mut(|g| {
                let g = g.as_mut().unwrap();
                g.flush();
                g.r.read_rect(16, 32, 1, 1, &mut px)
            });
            assert_eq!(px, [0; 4], "glVertex{name}: left half");
            assert_eq!(glGetError(ctx), GL_NO_ERROR, "glVertex{name}");
        }
    });
}

/// 2.7: TexCoord1 sets t = 0, r = 0, q = 1; TexCoord2 r = 0, q = 1; TexCoord3 q = 1; integer
/// coordinates are not normalized.
#[test]
fn tex_coord_variants() {
    crate::test_util::in_own_process(concat!(module_path!(), "::tex_coord_variants"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let p = SCRATCH + 0x100;
        let mut tc = |ctx: &mut Context| floats(ctx, GL_CURRENT_TEXTURE_COORDS, 4);
        glTexCoord1d(ctx, 0.5);
        assert_eq!(tc(ctx), [0.5, 0., 0., 1.]);
        glTexCoord1f(ctx, 0.25);
        assert_eq!(tc(ctx), [0.25, 0., 0., 1.]);
        glTexCoord1i(ctx, -3i32 as u32);
        assert_eq!(tc(ctx), [-3., 0., 0., 1.]);
        glTexCoord1s(ctx, 0x8000);
        assert_eq!(tc(ctx), [-32768., 0., 0., 1.]);
        glTexCoord2d(ctx, 0.5, 0.25);
        assert_eq!(tc(ctx), [0.5, 0.25, 0., 1.]);
        glTexCoord2f(ctx, 2., 3.);
        assert_eq!(tc(ctx), [2., 3., 0., 1.]);
        glTexCoord2i(ctx, 3, -4i32 as u32);
        assert_eq!(tc(ctx), [3., -4., 0., 1.]);
        glTexCoord2s(ctx, 7, 0xffff);
        assert_eq!(tc(ctx), [7., -1., 0., 1.]);
        glTexCoord3d(ctx, 1., 2., 3.);
        assert_eq!(tc(ctx), [1., 2., 3., 1.]);
        glTexCoord3f(ctx, 0.5, 0.5, 0.5);
        assert_eq!(tc(ctx), [0.5, 0.5, 0.5, 1.]);
        glTexCoord3i(ctx, 1, 2, 3);
        assert_eq!(tc(ctx), [1., 2., 3., 1.]);
        glTexCoord3s(ctx, 4, 5, 6);
        assert_eq!(tc(ctx), [4., 5., 6., 1.]);
        glTexCoord4d(ctx, 1., 2., 3., 4.);
        assert_eq!(tc(ctx), [1., 2., 3., 4.]);
        glTexCoord4f(ctx, 0.5, 1., 1.5, 2.);
        assert_eq!(tc(ctx), [0.5, 1., 1.5, 2.]);
        glTexCoord4i(ctx, 1, 2, 3, 4);
        assert_eq!(tc(ctx), [1., 2., 3., 4.]);
        glTexCoord4s(ctx, 5, 6, 7, 8);
        assert_eq!(tc(ctx), [5., 6., 7., 8.]);
        put::<f64>(ctx, p, &[1., 2., 3., 4.]);
        glTexCoord1dv(ctx, p);
        assert_eq!(tc(ctx), [1., 0., 0., 1.]);
        glTexCoord2dv(ctx, p);
        assert_eq!(tc(ctx), [1., 2., 0., 1.]);
        glTexCoord3dv(ctx, p);
        assert_eq!(tc(ctx), [1., 2., 3., 1.]);
        glTexCoord4dv(ctx, p);
        assert_eq!(tc(ctx), [1., 2., 3., 4.]);
        put::<f32>(ctx, p, &[5., 6., 7., 8.]);
        glTexCoord1fv(ctx, p);
        assert_eq!(tc(ctx), [5., 0., 0., 1.]);
        glTexCoord2fv(ctx, p);
        assert_eq!(tc(ctx), [5., 6., 0., 1.]);
        glTexCoord3fv(ctx, p);
        assert_eq!(tc(ctx), [5., 6., 7., 1.]);
        glTexCoord4fv(ctx, p);
        assert_eq!(tc(ctx), [5., 6., 7., 8.]);
        put::<i32>(ctx, p, &[-1, -2, -3, -4]);
        glTexCoord1iv(ctx, p);
        assert_eq!(tc(ctx), [-1., 0., 0., 1.]);
        glTexCoord2iv(ctx, p);
        assert_eq!(tc(ctx), [-1., -2., 0., 1.]);
        glTexCoord3iv(ctx, p);
        assert_eq!(tc(ctx), [-1., -2., -3., 1.]);
        glTexCoord4iv(ctx, p);
        assert_eq!(tc(ctx), [-1., -2., -3., -4.]);
        put::<i16>(ctx, p, &[9, -10, 11, -12]);
        glTexCoord1sv(ctx, p);
        assert_eq!(tc(ctx), [9., 0., 0., 1.]);
        glTexCoord2sv(ctx, p);
        assert_eq!(tc(ctx), [9., -10., 0., 1.]);
        glTexCoord3sv(ctx, p);
        assert_eq!(tc(ctx), [9., -10., 11., 1.]);
        glTexCoord4sv(ctx, p);
        assert_eq!(tc(ctx), [9., -10., 11., -12.]);
    });
}

/// 2.7 and table 2.6: integer normals are normalized like signed colors; the initial normal
/// is (0, 0, 1) (table 6.5). glGetIntegerv maps normals like colors (6.1.2).
#[test]
fn normal_variants() {
    crate::test_util::in_own_process(concat!(module_path!(), "::normal_variants"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let p = SCRATCH + 0x100;
        let mut n = |ctx: &mut Context| floats(ctx, GL_CURRENT_NORMAL, 3);
        assert_eq!(n(ctx), [0., 0., 1.]);
        glNormal3b(ctx, 127, -128i32 as u32, 127);
        assert!(close(&n(ctx), &[1., -1., 1.]));
        glNormal3s(ctx, 0x8000, 32767, 0x8000);
        assert!(close(&n(ctx), &[-1., 1., -1.]));
        glNormal3i(ctx, i32::MAX as u32, i32::MAX as u32, i32::MIN as u32);
        assert!(close(&n(ctx), &[1., 1., -1.]));
        glNormal3d(ctx, 0.5, -0.25, 2.);
        assert_eq!(n(ctx), [0.5, -0.25, 2.]);
        glNormal3f(ctx, 0., 1., 0.);
        assert_eq!(n(ctx), [0., 1., 0.]);
        assert_eq!(ints(ctx, GL_CURRENT_NORMAL, 3), [0, i32::MAX, 0]);
        put::<i8>(ctx, p, &[-128, 127, -128]);
        glNormal3bv(ctx, p);
        assert!(close(&n(ctx), &[-1., 1., -1.]));
        put::<i16>(ctx, p, &[32767, 32767, -32768]);
        glNormal3sv(ctx, p);
        assert!(close(&n(ctx), &[1., 1., -1.]));
        put::<i32>(ctx, p, &[i32::MIN, i32::MAX, i32::MIN]);
        glNormal3iv(ctx, p);
        assert!(close(&n(ctx), &[-1., 1., -1.]));
        put::<f32>(ctx, p, &[0.25, 0.5, 0.75]);
        glNormal3fv(ctx, p);
        assert_eq!(n(ctx), [0.25, 0.5, 0.75]);
        put::<f64>(ctx, p, &[0.75, 0.5, 0.25]);
        glNormal3dv(ctx, p);
        assert_eq!(n(ctx), [0.75, 0.5, 0.25]);
    });
}

/// 2.7: the current color index (initially 1, table 6.5) and edge flag (initially TRUE,
/// table 6.5); indices aren't normalized.
#[test]
fn index_and_edge_flag() {
    crate::test_util::in_own_process(concat!(module_path!(), "::index_and_edge_flag"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let p = SCRATCH + 0x100;
        let mut i = |ctx: &mut Context| floats(ctx, GL_CURRENT_INDEX, 1)[0];
        assert_eq!(i(ctx), 1.);
        glIndexd(ctx, 2.5);
        assert_eq!(i(ctx), 2.5);
        glIndexf(ctx, 3.5);
        assert_eq!(i(ctx), 3.5);
        glIndexi(ctx, 7);
        assert_eq!(i(ctx), 7.);
        glIndexs(ctx, 9);
        assert_eq!(i(ctx), 9.);
        glIndexub(ctx, 200);
        assert_eq!(i(ctx), 200.);
        put::<f64>(ctx, p, &[4.5]);
        glIndexdv(ctx, p);
        assert_eq!(i(ctx), 4.5);
        put::<f32>(ctx, p, &[5.5]);
        glIndexfv(ctx, p);
        assert_eq!(i(ctx), 5.5);
        put::<i32>(ctx, p, &[11]);
        glIndexiv(ctx, p);
        assert_eq!(i(ctx), 11.);
        put::<i16>(ctx, p, &[12]);
        glIndexsv(ctx, p);
        assert_eq!(i(ctx), 12.);
        put::<u8>(ctx, p, &[13]);
        glIndexubv(ctx, p);
        assert_eq!(i(ctx), 13.);
        assert_eq!(floats(ctx, GL_EDGE_FLAG, 1), [1.]);
        glEdgeFlag(ctx, 0);
        assert_eq!(floats(ctx, GL_EDGE_FLAG, 1), [0.]);
        put::<u8>(ctx, p, &[1]);
        glEdgeFlagv(ctx, p);
        assert_eq!(floats(ctx, GL_EDGE_FLAG, 1), [1.]);
    });
}

/// 2.6.3 (piglit gl-1.0 beginend-coverage): a command not allowed between glBegin and glEnd
/// is GL_INVALID_OPERATION and does nothing; glGetError there is itself an error and returns 0;
/// glBegin inside, glEnd outside, are errors; a bad mode is GL_INVALID_ENUM (2.6.1). The error
/// flag keeps the first error (2.5).
#[test]
fn begin_end_rules() {
    crate::test_util::in_own_process(concat!(module_path!(), "::begin_end_rules"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        glEnd(ctx);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        glBegin(ctx, 10);
        assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
        // A disallowed command inside: no effect, the error after glEnd.
        clear(ctx, [0., 0., 0., 0.]);
        glBegin(ctx, GL_TRIANGLES);
        glClearColor(ctx, 1., 0., 0., 1.);
        glClear(ctx, GL_COLOR_BUFFER_BIT);
        glEnd(ctx);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
        assert_eq!(center(), [0; 4]);
        // glGetError inside returns 0 and sets GL_INVALID_OPERATION.
        glBegin(ctx, GL_TRIANGLES);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        glEnd(ctx);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
        // glBegin inside glBegin.
        glBegin(ctx, GL_TRIANGLES);
        glBegin(ctx, GL_TRIANGLES);
        glEnd(ctx);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
        // Allowed inside: vertex attributes, glCallList (piglit's ok_tests).
        glBegin(ctx, GL_TRIANGLES);
        glColor3f(ctx, 1., 1., 1.);
        glTexCoord2f(ctx, 0., 0.);
        glNormal3f(ctx, 0., 0., 1.);
        glIndexi(ctx, 1);
        glEdgeFlag(ctx, 1);
        glCallList(ctx, 1);
        glVertex2f(ctx, 0., 0.);
        glEnd(ctx);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        // The first error stays until read.
        glEnd(ctx);
        glMatrixMode(ctx, 0x1800 - 1);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
    });
}

/// 5.4: glGenLists reserves names glIsList reports; glDeleteLists frees them; GL_COMPILE
/// records without executing and GL_COMPILE_AND_EXECUTE does both; the list state is
/// queryable (table 6.27); the errors 5.4 lists.
#[test]
fn display_lists() {
    crate::test_util::in_own_process(concat!(module_path!(), "::display_lists"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        assert_eq!(glGenLists(ctx, 0), 0);
        let l = glGenLists(ctx, 3);
        assert_ne!(l, 0);
        for i in 0..3 {
            assert_eq!(glIsList(ctx, l + i), 1);
        }
        assert_eq!(glIsList(ctx, l + 3), 0);
        let m = glGenLists(ctx, 2);
        assert!(m + 1 < l || m > l + 2, "{m} overlaps {l}..{}", l + 2);
        glDeleteLists(ctx, l + 1, 2);
        assert_eq!(glIsList(ctx, l), 1);
        assert_eq!(glIsList(ctx, l + 1), 0);
        assert_eq!(glIsList(ctx, l + 2), 0);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        // GL_COMPILE: nothing runs until glCallList (piglit dlist-clear).
        clear(ctx, [0., 0., 0., 0.]);
        glNewList(ctx, l, GL_COMPILE);
        assert_eq!(ints(ctx, GL_LIST_INDEX, 1), [l as i32]);
        assert_eq!(ints(ctx, GL_LIST_MODE, 1), [GL_COMPILE as i32]);
        glClearColor(ctx, 0., 1., 0., 1.);
        glClear(ctx, GL_COLOR_BUFFER_BIT);
        glEndList(ctx);
        assert_eq!(ints(ctx, GL_LIST_INDEX, 1), [0]);
        assert_eq!(center(), [0; 4]);
        glCallList(ctx, l);
        assert_eq!(center(), [0, 255, 0, 255]);
        // GL_COMPILE_AND_EXECUTE: runs now and again.
        glNewList(ctx, m, GL_COMPILE_AND_EXECUTE);
        glClearColor(ctx, 1., 0., 0., 1.);
        glClear(ctx, GL_COLOR_BUFFER_BIT);
        glEndList(ctx);
        assert_eq!(center(), [255, 0, 0, 255]);
        glCallList(ctx, l);
        assert_eq!(center(), [0, 255, 0, 255]);
        glCallList(ctx, m);
        assert_eq!(center(), [255, 0, 0, 255]);
        // Pointer arguments are read when compiled (5.4).
        let p = SCRATCH + 0x100;
        put::<f32>(ctx, p, &[0., 0., 1.]);
        glNewList(ctx, m, GL_COMPILE);
        glColor3fv(ctx, p);
        glEndList(ctx);
        put::<f32>(ctx, p, &[1., 0., 0.]);
        glColor3f(ctx, 1., 1., 1.);
        glCallList(ctx, m);
        assert_eq!(color(ctx), [0., 0., 1., 1.]);
        // Commands 5.4 executes immediately aren't compiled: glGenLists, glIsList.
        glNewList(ctx, m, GL_COMPILE);
        let k = glGenLists(ctx, 1);
        assert_ne!(k, 0);
        assert_eq!(glIsList(ctx, k), 1);
        glEndList(ctx);
        // Errors: name 0, a bad mode, glNewList inside glNewList, glEndList without one, a
        // negative range.
        glNewList(ctx, 0, GL_COMPILE);
        assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
        glNewList(ctx, k, 0x1302);
        assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
        glEndList(ctx);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
        glNewList(ctx, k, GL_COMPILE);
        glNewList(ctx, k + 1, GL_COMPILE);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
        glEndList(ctx);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        assert_eq!(glGenLists(ctx, -1), 0);
        assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
        glDeleteLists(ctx, k, -1);
        assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
        assert_eq!(ints(ctx, GL_MAX_LIST_NESTING, 1)[0] >= 64, true);
        // An undefined list does nothing.
        glCallList(ctx, 0xdead);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
    });
}

/// 5.4 (piglit gl-1.0 beginend-coverage's test_dlist_*): a list compiled with GL_COMPILE
/// generates no error until it runs; one with a Begin/End error fails when called.
#[test]
fn list_errors_happen_when_run() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::list_errors_happen_when_run"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            let l = glGenLists(ctx, 1);
            glNewList(ctx, l, GL_COMPILE);
            glBegin(ctx, 0);
            glClearColor(ctx, 0., 0., 0., 0.);
            glEnd(ctx);
            glEndList(ctx);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
            glCallList(ctx, l);
            assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
            // Called between Begin and End, a list of a disallowed command fails too.
            glNewList(ctx, l, GL_COMPILE);
            glClearColor(ctx, 0., 0., 0., 0.);
            glEndList(ctx);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
            glBegin(ctx, 0);
            glCallList(ctx, l);
            glEnd(ctx);
            assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
            // GL_COMPILE_AND_EXECUTE: the error now and again when called.
            glNewList(ctx, l, GL_COMPILE_AND_EXECUTE);
            glBegin(ctx, 0);
            glClearColor(ctx, 0., 0., 0., 0.);
            glEnd(ctx);
            glEndList(ctx);
            assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
            glCallList(ctx, l);
            assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
            // piglit's test_endlist: glEndList inside Begin/End fails and leaves the list open.
            glNewList(ctx, l, GL_COMPILE_AND_EXECUTE);
            glBegin(ctx, 0);
            glEndList(ctx);
            glEnd(ctx);
            assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
            assert_eq!(ints(ctx, GL_LIST_INDEX, 1), [l as i32]);
            glEndList(ctx);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
        },
    );
}

/// 5.4: glCallLists offsets each name by glListBase (read when it runs), with the types'
/// layouts (GL_2_BYTES big-endian pairs...); a list calling itself stops at the nesting limit.
#[test]
fn call_lists_and_nesting() {
    crate::test_util::in_own_process(concat!(module_path!(), "::call_lists_and_nesting"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let base = glGenLists(ctx, 3);
        for (i, c) in [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]]
            .iter()
            .enumerate()
        {
            glNewList(ctx, base + i as u32, GL_COMPILE);
            glColor3f(ctx, c[0], c[1], c[2]);
            glEndList(ctx);
        }
        let p = SCRATCH + 0x100;
        glListBase(ctx, base);
        assert_eq!(ints(ctx, GL_LIST_BASE, 1), [base as i32]);
        put::<u8>(ctx, p, &[2, 1]);
        glCallLists(ctx, 1, 0x1401, p); // GL_UNSIGNED_BYTE
        assert_eq!(color(ctx), [0., 0., 1., 1.]);
        glCallLists(ctx, 2, 0x1401, p); // the last one called wins
        assert_eq!(color(ctx), [0., 1., 0., 1.]);
        put::<u8>(ctx, p, &[0, 2]);
        glCallLists(ctx, 1, 0x1407, p); // GL_2_BYTES: 0 * 256 + 2
        assert_eq!(color(ctx), [0., 0., 1., 1.]);
        put::<u8>(ctx, p, &[0, 0, 0, 1]);
        glCallLists(ctx, 1, 0x1409, p); // GL_4_BYTES
        assert_eq!(color(ctx), [0., 1., 0., 1.]);
        put::<f32>(ctx, p, &[0.]);
        glCallLists(ctx, 1, 0x1406, p); // GL_FLOAT
        assert_eq!(color(ctx), [1., 0., 0., 1.]);
        glCallLists(ctx, 1, 0x1234, p);
        assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
        glCallLists(ctx, -1, 0x1401, p);
        assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
        // glListBase applies when the call runs, not when it's compiled.
        let outer = glGenLists(ctx, 1);
        put::<u8>(ctx, p, &[1]);
        glListBase(ctx, 0);
        glNewList(ctx, outer, GL_COMPILE);
        glCallLists(ctx, 1, 0x1401, p);
        glEndList(ctx);
        glListBase(ctx, base);
        glCallList(ctx, outer);
        assert_eq!(color(ctx), [0., 1., 0., 1.]);
        // A list calling itself ends (GL_MAX_LIST_NESTING).
        let rec = glGenLists(ctx, 1);
        glNewList(ctx, rec, GL_COMPILE);
        glCallList(ctx, rec);
        glEndList(ctx);
        glCallList(ctx, rec);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
    });
}

/// 5.4: vertex arrays in a list are read when it's compiled; the list draws those vertices.
#[test]
fn draw_arrays_in_a_list_read_at_compile() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::draw_arrays_in_a_list_read_at_compile"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            const GL_VERTEX_ARRAY: u32 = 0x8074;
            const GL_FLOAT: u32 = 0x1406;
            let p = SCRATCH + 0x200;
            put::<f32>(ctx, p, &[-1., -1., 1., -1., 1., 1., -1., 1.]);
            glVertexPointer(ctx, 2, GL_FLOAT, 0, p);
            glEnableClientState(ctx, GL_VERTEX_ARRAY);
            let l = glGenLists(ctx, 1);
            glNewList(ctx, l, GL_COMPILE);
            glDrawArrays(ctx, GL_QUADS, 0, 4);
            glEndList(ctx);
            // The array now covers nothing; the list keeps the old vertices.
            put::<f32>(ctx, p, &[0.; 8]);
            clear(ctx, [0., 0., 0., 0.]);
            glColor3f(ctx, 1., 1., 1.);
            glCallList(ctx, l);
            assert_eq!(center(), [255; 4]);
            clear(ctx, [0., 0., 0., 0.]);
            glDrawArrays(ctx, GL_QUADS, 0, 4);
            assert_eq!(center(), [0; 4]);
        },
    );
}

/// 2.9.2: glRotate, glScale, glTranslate and glLoad/MultMatrix (column-major) on the current
/// matrix, read back with glGet*v (table 6.6); glMatrixMode of a bad mode is GL_INVALID_ENUM.
#[test]
fn matrix_commands() {
    crate::test_util::in_own_process(concat!(module_path!(), "::matrix_commands"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let mv = |ctx: &mut Context| floats(ctx, GL_MODELVIEW_MATRIX, 16);
        #[rustfmt::skip]
    let ident = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        assert_eq!(mv(ctx), ident);
        assert_eq!(ints(ctx, GL_MATRIX_MODE, 1), [GL_MODELVIEW as i32]);
        // 90 degrees about z: x -> y, y -> -x.
        glRotatef(ctx, 90., 0., 0., 1.);
        #[rustfmt::skip]
    let rz = [0., 1., 0., 0., -1., 0., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1.];
        assert!(close(&mv(ctx), &rz), "{:?}", mv(ctx));
        glLoadIdentity(ctx);
        // The axis is normalized: (0, 0, 2) is z.
        glRotated(ctx, 90., 0., 0., 2.);
        assert!(close(&mv(ctx), &rz));
        // 180 about x: y -> -y, z -> -z.
        glLoadIdentity(ctx);
        glRotatef(ctx, 180., 1., 0., 0.);
        #[rustfmt::skip]
    let rx = [1., 0., 0., 0., 0., -1., 0., 0., 0., 0., -1., 0., 0., 0., 0., 1.];
        assert!(close(&mv(ctx), &rx), "{:?}", mv(ctx));
        glLoadIdentity(ctx);
        glScalef(ctx, 2., 3., 4.);
        glScaled(ctx, 0.5, 2., 1.);
        #[rustfmt::skip]
    let s = [1., 0., 0., 0., 0., 6., 0., 0., 0., 0., 4., 0., 0., 0., 0., 1.];
        assert_eq!(mv(ctx), s);
        glLoadIdentity(ctx);
        glTranslated(ctx, 1., 2., 3.);
        glTranslatef(ctx, 1., 1., 1.);
        #[rustfmt::skip]
    let t = [1., 0., 0., 0., 0., 1., 0., 0., 0., 0., 1., 0., 2., 3., 4., 1.];
        assert_eq!(mv(ctx), t);
        // glMultMatrixd post-multiplies: T * S.
        let p = SCRATCH + 0x100;
        #[rustfmt::skip]
    put::<f64>(ctx, p, &[2., 0., 0., 0., 0., 2., 0., 0., 0., 0., 2., 0., 0., 0., 0., 1.]);
        glMultMatrixd(ctx, p);
        #[rustfmt::skip]
    let ts = [2., 0., 0., 0., 0., 2., 0., 0., 0., 0., 2., 0., 2., 3., 4., 1.];
        assert_eq!(mv(ctx), ts);
        glLoadMatrixd(ctx, p);
        #[rustfmt::skip]
    let s2 = [2., 0., 0., 0., 0., 2., 0., 0., 0., 0., 2., 0., 0., 0., 0., 1.];
        assert_eq!(mv(ctx), s2);
        // The projection matrix is its own.
        glMatrixMode(ctx, GL_PROJECTION);
        assert_eq!(floats(ctx, GL_PROJECTION_MATRIX, 16), ident);
        glMatrixMode(ctx, 0x1234);
        assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
        assert_eq!(ints(ctx, GL_MATRIX_MODE, 1), [GL_PROJECTION as i32]);
        glMatrixMode(ctx, GL_MODELVIEW);
        // A rotation draws: a quad over the right half, turned 180 degrees about y, covers the
        // left half.
        glLoadIdentity(ctx);
        clear(ctx, [0., 0., 0., 0.]);
        glRotatef(ctx, 180., 0., 1., 0.);
        glColor3f(ctx, 1., 1., 1.);
        glBegin(ctx, GL_QUADS);
        for (x, y) in [(0.1, -1.), (1., -1.), (1., 1.), (0.1, 1.)] {
            glVertex2f(ctx, x, y);
        }
        glEnd(ctx);
        let mut px = [[0u8; 4]; 2];
        GL.with_borrow_mut(|g| {
            let g = g.as_mut().unwrap();
            g.flush();
            g.r.read_rect(16, 32, 1, 1, &mut px[0]);
            g.r.read_rect(48, 32, 1, 1, &mut px[1]);
        });
        assert_eq!(px, [[255; 4], [0; 4]]);
    });
}

/// 2.9.2: glPushMatrix and glPopMatrix per mode, the depth (table 6.6), and a full or empty
/// stack's GL_STACK_OVERFLOW / GL_STACK_UNDERFLOW leaving it as it was.
#[test]
fn matrix_stacks() {
    crate::test_util::in_own_process(concat!(module_path!(), "::matrix_stacks"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let max = ints(ctx, GL_MAX_MODELVIEW_STACK_DEPTH, 1)[0];
        assert!(max >= 32, "{max}"); // GL 1.1 table 6.28's minimum
        assert_eq!(ints(ctx, GL_MODELVIEW_STACK_DEPTH, 1), [1]);
        glPopMatrix(ctx);
        assert_eq!(glGetError(ctx), GL_STACK_UNDERFLOW);
        glTranslatef(ctx, 1., 0., 0.);
        glPushMatrix(ctx);
        glTranslatef(ctx, 1., 0., 0.);
        assert_eq!(ints(ctx, GL_MODELVIEW_STACK_DEPTH, 1), [2]);
        assert_eq!(ints(ctx, GL_PROJECTION_STACK_DEPTH, 1), [1]);
        glPopMatrix(ctx);
        assert_eq!(floats(ctx, GL_MODELVIEW_MATRIX, 16)[12], 1.);
        for _ in 1..max {
            glPushMatrix(ctx);
        }
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        assert_eq!(ints(ctx, GL_MODELVIEW_STACK_DEPTH, 1), [max]);
        glPushMatrix(ctx);
        assert_eq!(glGetError(ctx), GL_STACK_OVERFLOW);
        assert_eq!(ints(ctx, GL_MODELVIEW_STACK_DEPTH, 1), [max]);
    });
}

/// 2.13.7, table 2.9: with GL_FLAT a primitive takes its provoking vertex's color: the last
/// vertex of a triangle or quad, the first of a polygon; GL_SHADE_MODEL reads back; a bad mode
/// is GL_INVALID_ENUM.
#[test]
fn flat_shading_uses_the_provoking_vertex() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::flat_shading_uses_the_provoking_vertex"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            const GL_SHADE_MODEL: u32 = 0x0b54;
            const GL_FLAT: u32 = 0x1d00;
            const GL_SMOOTH: u32 = 0x1d01;
            const GL_POLYGON: u32 = 9;
            assert_eq!(ints(ctx, GL_SHADE_MODEL, 1), [GL_SMOOTH as i32]);
            glShadeModel(ctx, GL_FLAT);
            assert_eq!(ints(ctx, GL_SHADE_MODEL, 1), [GL_FLAT as i32]);
            let colors = [[255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 0]];
            let quad = |ctx: &mut Context, mode: u32| {
                clear(ctx, [0., 0., 0., 0.]);
                glBegin(ctx, mode);
                for (c, (x, y)) in colors
                    .iter()
                    .zip([(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)])
                {
                    glColor3ub(ctx, c[0], c[1], c[2]);
                    glVertex2f(ctx, x, y);
                }
                glEnd(ctx);
                center()
            };
            assert_eq!(quad(ctx, GL_QUADS), [255, 255, 0, 255]); // the 4th vertex
            assert_eq!(quad(ctx, GL_POLYGON), [255, 0, 0, 255]); // the 1st vertex
            glShadeModel(ctx, 0x1234);
            assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
            assert_eq!(ints(ctx, GL_SHADE_MODEL, 1), [GL_FLAT as i32]);
            glShadeModel(ctx, GL_SMOOTH);
            let px = quad(ctx, GL_QUADS);
            assert!(px != [255, 255, 0, 255] && px != [255, 0, 0, 255], "{px:?}");
        },
    );
}

/// 2.10: glRect(x1, y1, x2, y2) is a polygon (x1, y1), (x2, y1), (x2, y2), (x1, y2) with the
/// current attributes; every form, integer corners unnormalized; inside glBegin/glEnd it is
/// GL_INVALID_OPERATION (2.6.3); compiled into lists (piglit dlist-beginend uses glRectf).
#[test]
fn rect_variants() {
    crate::test_util::in_own_process(concat!(module_path!(), "::rect_variants"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        let p = SCRATCH + 0x100;
        let q = SCRATCH + 0x200;
        glMatrixMode(ctx, GL_PROJECTION);
        glOrtho(ctx, 0., 2., 0., 2., -1., 1.);
        glMatrixMode(ctx, GL_MODELVIEW);
        // Each draws the right half: x 1..2 over the whole height.
        type Draw = fn(&mut Context, u32, u32);
        let forms: Vec<(&str, Draw)> = vec![
            ("d", |c, _, _| glRectd(c, 1., 0., 2., 2.)),
            ("f", |c, _, _| glRectf(c, 1., 0., 2., 2.)),
            ("i", |c, _, _| glRecti(c, 1, 0, 2, 2)),
            ("s", |c, _, _| glRects(c, 1, 0, 2, 2)),
            ("dv", |c, p, q| {
                put::<f64>(c, p, &[1., 0.]);
                put::<f64>(c, q, &[2., 2.]);
                glRectdv(c, p, q)
            }),
            ("fv", |c, p, q| {
                put::<f32>(c, p, &[1., 0.]);
                put::<f32>(c, q, &[2., 2.]);
                glRectfv(c, p, q)
            }),
            ("iv", |c, p, q| {
                put::<i32>(c, p, &[1, 0]);
                put::<i32>(c, q, &[2, 2]);
                glRectiv(c, p, q)
            }),
            ("sv", |c, p, q| {
                put::<i16>(c, p, &[1, 0]);
                put::<i16>(c, q, &[2, 2]);
                glRectsv(c, p, q)
            }),
        ];
        let px = |x: i32| {
            let mut v = [0u8; 4];
            GL.with_borrow_mut(|g| {
                let g = g.as_mut().unwrap();
                g.flush();
                g.r.read_rect(x, 32, 1, 1, &mut v)
            });
            v
        };
        for (name, form) in forms {
            clear(ctx, [0., 0., 0., 0.]);
            glColor3f(ctx, 0., 1., 0.);
            form(ctx, p, q);
            assert_eq!((px(48), px(16)), ([0, 255, 0, 255], [0; 4]), "glRect{name}");
        }
        glBegin(ctx, GL_TRIANGLES);
        glRectf(ctx, 0., 0., 2., 2.);
        glEnd(ctx);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
        // Compiled: drawn when the list runs.
        let l = glGenLists(ctx, 1);
        glNewList(ctx, l, GL_COMPILE);
        glRectf(ctx, 0., 0., 1., 2.);
        glEndList(ctx);
        clear(ctx, [0., 0., 0., 0.]);
        assert_eq!(px(16), [0; 4]);
        glCallList(ctx, l);
        assert_eq!(px(16), [0, 255, 0, 255]);
    });
}

/// 2.12 and 2.10.1: the raster position is the point through the matrices into window
/// coordinates (xw = (xd + 1) w / 2 + x, zw = (f - n) zd / 2 + (n + f) / 2), with the current
/// color and texture coordinates; clipped away it's invalid. Initial values: table 6.5.
/// GL_VIEWPORT is initially the window (2.10.1).
#[test]
fn raster_position() {
    crate::test_util::in_own_process(concat!(module_path!(), "::raster_position"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        const POS: u32 = 0x0b07;
        const VALID: u32 = 0x0b08;
        const RCOLOR: u32 = 0x0b04;
        const RTC: u32 = 0x0b06;
        const DIST: u32 = 0x0b09;
        const GL_VIEWPORT: u32 = 0x0ba2;
        let p = SCRATCH + 0x100;
        assert_eq!(floats(ctx, POS, 4), [0., 0., 0., 1.]);
        assert_eq!(floats(ctx, VALID, 1), [1.]);
        assert_eq!(floats(ctx, RCOLOR, 4), [1., 1., 1., 1.]);
        assert_eq!(ints(ctx, GL_VIEWPORT, 4), [0, 0, 64, 64]);
        // Identity matrices, viewport (0, 0, 64, 64), depth range [0, 1]: (0.5, -0.5, 0.5) lands at
        // (48, 16, 0.75).
        glColor4f(ctx, 0.25, 0.5, 0.75, 1.);
        glTexCoord2f(ctx, 0.5, 0.25);
        glRasterPos3f(ctx, 0.5, -0.5, 0.5);
        assert_eq!(floats(ctx, POS, 4), [48., 16., 0.75, 1.]);
        assert_eq!(floats(ctx, VALID, 1), [1.]);
        assert_eq!(floats(ctx, RCOLOR, 4), [0.25, 0.5, 0.75, 1.]);
        assert_eq!(floats(ctx, RTC, 4), [0.5, 0.25, 0., 1.]);
        assert!(close(&floats(ctx, DIST, 1), &[(0.75f32).sqrt()]));
        // Through a viewport and depth range of its own and a translation; integer forms.
        glViewport(ctx, 10, 20, 32, 16);
        glDepthRange(ctx, 0.5, 1.);
        glTranslatef(ctx, 0.5, 0., 0.);
        glRasterPos2i(ctx, 0, 1);
        assert_eq!(floats(ctx, POS, 4), [10. + 1.5 * 16., 20. + 16., 0.75, 1.]);
        glLoadIdentity(ctx);
        let forms: [(&str, fn(&mut Context, u32)); 22] = [
            ("2d", |c, _| glRasterPos2d(c, 0., 1.)),
            ("2f", |c, _| glRasterPos2f(c, 0., 1.)),
            ("2s", |c, _| glRasterPos2s(c, 0, 1)),
            ("3d", |c, _| glRasterPos3d(c, 0., 1., 0.)),
            ("3i", |c, _| glRasterPos3i(c, 0, 1, 0)),
            ("3s", |c, _| glRasterPos3s(c, 0, 1, 0)),
            ("4d", |c, _| glRasterPos4d(c, 0., 2., 0., 2.)),
            ("4f", |c, _| glRasterPos4f(c, 0., 1., 0., 1.)),
            ("4i", |c, _| glRasterPos4i(c, 0, 2, 0, 2)),
            ("4s", |c, _| glRasterPos4s(c, 0, 1, 0, 1)),
            ("2dv", |c, p| {
                put::<f64>(c, p, &[0., 1.]);
                glRasterPos2dv(c, p)
            }),
            ("2fv", |c, p| {
                put::<f32>(c, p, &[0., 1.]);
                glRasterPos2fv(c, p)
            }),
            ("2iv", |c, p| {
                put::<i32>(c, p, &[0, 1]);
                glRasterPos2iv(c, p)
            }),
            ("2sv", |c, p| {
                put::<i16>(c, p, &[0, 1]);
                glRasterPos2sv(c, p)
            }),
            ("3dv", |c, p| {
                put::<f64>(c, p, &[0., 1., 0.]);
                glRasterPos3dv(c, p)
            }),
            ("3fv", |c, p| {
                put::<f32>(c, p, &[0., 1., 0.]);
                glRasterPos3fv(c, p)
            }),
            ("3iv", |c, p| {
                put::<i32>(c, p, &[0, 1, 0]);
                glRasterPos3iv(c, p)
            }),
            ("3sv", |c, p| {
                put::<i16>(c, p, &[0, 1, 0]);
                glRasterPos3sv(c, p)
            }),
            ("4dv", |c, p| {
                put::<f64>(c, p, &[0., 1., 0., 1.]);
                glRasterPos4dv(c, p)
            }),
            ("4fv", |c, p| {
                put::<f32>(c, p, &[0., 1., 0., 1.]);
                glRasterPos4fv(c, p)
            }),
            ("4iv", |c, p| {
                put::<i32>(c, p, &[0, 1, 0, 1]);
                glRasterPos4iv(c, p)
            }),
            ("4sv", |c, p| {
                put::<i16>(c, p, &[0, 1, 0, 1]);
                glRasterPos4sv(c, p)
            }),
        ];
        for (name, form) in forms {
            glRasterPos2f(ctx, 0., 0.);
            form(ctx, p);
            let pos = floats(ctx, POS, 4);
            // (0, 1) with w = 1 or (0, 2) with w = 2: x 10 + 16, y 20 + 16, z 0.75, w as given.
            assert_eq!(pos[..3], [26., 36., 0.75], "glRasterPos{name}");
        }
        // Outside the clip volume: invalid (2.12).
        glRasterPos2f(ctx, 2., 0.);
        assert_eq!(floats(ctx, VALID, 1), [0.]);
        glRasterPos2f(ctx, 0., 0.);
        assert_eq!(floats(ctx, VALID, 1), [1.]);
        // Not between glBegin and glEnd (2.6.3).
        glBegin(ctx, GL_TRIANGLES);
        glRasterPos2f(ctx, 0., 0.);
        glEnd(ctx);
        assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
        glViewport(ctx, 0, 0, -1, 1);
        assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
    });
}

/// 6.1.12 (piglit beginend-coverage's glPushAttrib(GL_COLOR_BUFFER_BIT)): glPopAttrib puts back
/// only the pushed groups; the stack's depth and limits (table 6.29, at least 16).
#[test]
fn attrib_stack() {
    crate::test_util::in_own_process(concat!(module_path!(), "::attrib_stack"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
        const GL_CURRENT_BIT: u32 = 0x1;
        const GL_ENABLE_BIT: u32 = 0x2000;
        const GL_DEPTH_BUFFER_BIT: u32 = 0x100;
        const GL_ALL_ATTRIB_BITS: u32 = 0xffff_ffff;
        const GL_BLEND: u32 = 0x0be2;
        const GL_DEPTH_TEST: u32 = 0x0b71;
        const GL_LIGHTING: u32 = 0x0b50;
        const GL_COLOR_CLEAR_VALUE: u32 = 0x0c22;
        const GL_BLEND_SRC: u32 = 0x0be1;
        const GL_DEPTH_FUNC: u32 = 0x0b74;
        const GL_ATTRIB_STACK_DEPTH: u32 = 0x0bb0;
        const GL_MAX_ATTRIB_STACK_DEPTH: u32 = 0x0d35;
        let max = ints(ctx, GL_MAX_ATTRIB_STACK_DEPTH, 1)[0];
        assert!(max >= 16);
        glPopAttrib(ctx);
        assert_eq!(glGetError(ctx), GL_STACK_UNDERFLOW);
        // GL_COLOR_BUFFER_BIT: clear color and blend func come back; the current color doesn't.
        glClearColor(ctx, 0.25, 0.5, 0.75, 1.);
        glBlendFunc(ctx, 0x0302, 0x0303); // SRC_ALPHA, ONE_MINUS_SRC_ALPHA
        glDepthFunc(ctx, 0x0203); // LEQUAL
        glPushAttrib(ctx, GL_COLOR_BUFFER_BIT);
        assert_eq!(ints(ctx, GL_ATTRIB_STACK_DEPTH, 1), [1]);
        glClearColor(ctx, 1., 0., 0., 1.);
        glBlendFunc(ctx, 1, 1);
        glDepthFunc(ctx, 0x0207);
        glColor3f(ctx, 0., 1., 0.);
        glPopAttrib(ctx);
        assert_eq!(floats(ctx, GL_COLOR_CLEAR_VALUE, 4), [0.25, 0.5, 0.75, 1.]);
        assert_eq!(ints(ctx, GL_BLEND_SRC, 1), [0x0302]);
        assert_eq!(ints(ctx, GL_DEPTH_FUNC, 1), [0x0207]); // not in the group
        assert_eq!(color(ctx), [0., 1., 0., 1.]);
        // The restored clear color clears.
        glClear(ctx, GL_COLOR_BUFFER_BIT);
        assert_eq!(center(), [64, 128, 191, 255]);
        // GL_CURRENT_BIT and GL_DEPTH_BUFFER_BIT.
        glPushAttrib(ctx, GL_CURRENT_BIT | GL_DEPTH_BUFFER_BIT);
        glColor3f(ctx, 1., 0., 0.);
        glDepthFunc(ctx, 0x0201);
        glPopAttrib(ctx);
        assert_eq!(color(ctx), [0., 1., 0., 1.]);
        assert_eq!(ints(ctx, GL_DEPTH_FUNC, 1), [0x0207]);
        // GL_ENABLE_BIT: every enable, GLES-backed or not.
        glEnable(ctx, GL_BLEND);
        glPushAttrib(ctx, GL_ENABLE_BIT);
        glDisable(ctx, GL_BLEND);
        glEnable(ctx, GL_DEPTH_TEST);
        glEnable(ctx, GL_LIGHTING);
        glPopAttrib(ctx);
        assert_eq!(glIsEnabled(ctx, GL_BLEND), 1);
        assert_eq!(glIsEnabled(ctx, GL_DEPTH_TEST), 0);
        assert_eq!(glIsEnabled(ctx, GL_LIGHTING), 0);
        // A full stack.
        for _ in 0..max {
            glPushAttrib(ctx, GL_ALL_ATTRIB_BITS);
        }
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        glPushAttrib(ctx, GL_ALL_ATTRIB_BITS);
        assert_eq!(glGetError(ctx), GL_STACK_OVERFLOW);
        for _ in 0..max {
            glPopAttrib(ctx);
        }
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        assert_eq!(ints(ctx, GL_ATTRIB_STACK_DEPTH, 1), [0]);
    });
}

/// 6.1.12: glPushClientAttrib(GL_CLIENT_VERTEX_ARRAY_BIT) saves the arrays and their enables,
/// GL_CLIENT_PIXEL_STORE_BIT the pixel-store state; an empty stack underflows.
#[test]
fn client_attrib_stack() {
    crate::test_util::in_own_process(concat!(module_path!(), "::client_attrib_stack"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        const GL_VERTEX_ARRAY: u32 = 0x8074;
        const GL_UNPACK_ALIGNMENT: u32 = 0x0cf5;
        glPopClientAttrib(ctx);
        assert_eq!(glGetError(ctx), GL_STACK_UNDERFLOW);
        glEnableClientState(ctx, GL_VERTEX_ARRAY);
        glPixelStorei(ctx, GL_UNPACK_ALIGNMENT, 2);
        glPushClientAttrib(ctx, 0x2); // GL_CLIENT_VERTEX_ARRAY_BIT
        glDisableClientState(ctx, GL_VERTEX_ARRAY);
        glPixelStorei(ctx, GL_UNPACK_ALIGNMENT, 8);
        glPopClientAttrib(ctx);
        assert_eq!(glIsEnabled(ctx, GL_VERTEX_ARRAY), 1);
        assert_eq!(ints(ctx, GL_UNPACK_ALIGNMENT, 1), [8]);
        glPushClientAttrib(ctx, 0x1); // GL_CLIENT_PIXEL_STORE_BIT
        glPixelStorei(ctx, GL_UNPACK_ALIGNMENT, 1);
        glDisableClientState(ctx, GL_VERTEX_ARRAY);
        glPopClientAttrib(ctx);
        assert_eq!(ints(ctx, GL_UNPACK_ALIGNMENT, 1), [8]);
        assert_eq!(glIsEnabled(ctx, GL_VERTEX_ARRAY), 0);
    });
}

/// Draw a full-viewport quad in color `cf` with the 1x1 texture `texel` (of `format`) at the
/// current texture environment, and read the center pixel.
fn textured(ctx: &mut Context, format: u32, texel: &[u8], cf: [f32; 4]) -> [u8; 4] {
    const GL_TEXTURE_2D: u32 = 0x0de1;
    const GL_UNSIGNED_BYTE: u32 = 0x1401;
    const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
    const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
    const GL_NEAREST: i32 = 0x2600;
    const GL_UNPACK_ALIGNMENT: u32 = 0x0cf5;
    let p = SCRATCH + 0x200;
    put::<u8>(ctx, p, texel);
    glPixelStorei(ctx, GL_UNPACK_ALIGNMENT, 1);
    glBindTexture(ctx, GL_TEXTURE_2D, 1);
    glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexImage2D(
        ctx,
        GL_TEXTURE_2D,
        0,
        format as i32,
        1,
        1,
        0,
        format,
        GL_UNSIGNED_BYTE,
        p,
    );
    glEnable(ctx, GL_TEXTURE_2D);
    clear(ctx, [0., 0., 0., 0.]);
    glColor4f(ctx, cf[0], cf[1], cf[2], cf[3]);
    glBegin(ctx, GL_QUADS);
    for (x, y) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
        glTexCoord2f(ctx, 0.5, 0.5);
        glVertex2f(ctx, x, y);
    }
    glEnd(ctx);
    let px = center();
    glDisable(ctx, GL_TEXTURE_2D);
    px
}

/// Each component within one step of 8-bit rounding of the expected value.
fn near(px: [u8; 4], want: [f32; 4]) -> bool {
    px.iter()
        .zip(want)
        .all(|(&p, w)| (p as f32 - w * 255.).abs() <= 1.5)
}

/// GL 1.1 spec 3.8.5, table 3.11 (GL_ADD: GL 1.3 table 3.23): the texture function of each
/// mode for each base format, Cf/Af the fragment's color, Ct/At (Lt, It) the texel's, Cc/Ac
/// the environment color. Expected values are the table's formulas on these inputs.
#[test]
fn texture_environment_table_3_11() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::texture_environment_table_3_11"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            const GL_RGBA: u32 = 0x1908;
            const GL_RGB: u32 = 0x1907;
            const GL_ALPHA: u32 = 0x1906;
            const GL_LUMINANCE: u32 = 0x1909;
            const GL_LUMINANCE_ALPHA: u32 = 0x190a;
            let env = |ctx: &mut Context, mode: u32| {
                glTexEnvi(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, mode as i32)
            };
            let cf = [0.4, 0.6, 1.0, 0.8];
            // Texels 0.5 = 128/255 and 0.25 = 64/255, exactly as stored.
            let (h, q) = (128. / 255., 64. / 255.);
            let rgba = [128u8, 64, 255, 128];
            let (ct, at) = ([h, q, 1.], h);
            let cc = [0.2, 0.0, 1.0, 0.5];
            let p = SCRATCH + 0x300;
            put::<f32>(ctx, p, &cc);
            glTexEnvfv(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR, p);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);

            // The initial mode is GL_MODULATE (table 6.13): Cf Ct, Af At.
            let m = [cf[0] * ct[0], cf[1] * ct[1], cf[2] * ct[2], cf[3] * at];
            let px = textured(ctx, GL_RGBA, &rgba, cf);
            assert!(near(px, m), "MODULATE RGBA {px:?} want {m:?}");

            env(ctx, GL_REPLACE); // RGBA: Ct, At
            let px = textured(ctx, GL_RGBA, &rgba, cf);
            assert!(near(px, [h, q, 1., h]), "REPLACE RGBA {px:?}");
            let px = textured(ctx, GL_RGB, &rgba[..3], cf); // RGB: Ct, Af
            assert!(near(px, [h, q, 1., cf[3]]), "REPLACE RGB {px:?}");
            let px = textured(ctx, GL_ALPHA, &[128], cf); // ALPHA: Cf, At
            assert!(near(px, [cf[0], cf[1], cf[2], h]), "REPLACE ALPHA {px:?}");
            let px = textured(ctx, GL_LUMINANCE, &[64], cf); // LUMINANCE: Lt, Af
            assert!(near(px, [q, q, q, cf[3]]), "REPLACE LUMINANCE {px:?}");
            let px = textured(ctx, GL_LUMINANCE_ALPHA, &[64, 128], cf); // Lt, At
            assert!(near(px, [q, q, q, h]), "REPLACE LUMINANCE_ALPHA {px:?}");

            env(ctx, GL_MODULATE);
            let px = textured(ctx, GL_ALPHA, &[128], cf); // ALPHA: Cf, Af At
            assert!(
                near(px, [cf[0], cf[1], cf[2], cf[3] * h]),
                "MODULATE ALPHA {px:?}"
            );
            let px = textured(ctx, GL_LUMINANCE, &[64], cf); // Cf Lt, Af
            assert!(
                near(px, [cf[0] * q, cf[1] * q, cf[2] * q, cf[3]]),
                "MODULATE LUMINANCE {px:?}"
            );

            env(ctx, GL_DECAL); // RGBA: Cf (1 - At) + Ct At, Af
            let mix = |f: f32, t: f32, a: f32| f * (1. - a) + t * a;
            let px = textured(ctx, GL_RGBA, &rgba, cf);
            let want = [
                mix(cf[0], ct[0], at),
                mix(cf[1], ct[1], at),
                mix(cf[2], ct[2], at),
                cf[3],
            ];
            assert!(near(px, want), "DECAL RGBA {px:?} want {want:?}");
            let px = textured(ctx, GL_RGB, &rgba[..3], cf); // RGB: Ct, Af
            assert!(near(px, [h, q, 1., cf[3]]), "DECAL RGB {px:?}");

            env(ctx, GL_BLEND); // RGBA: Cf (1 - Ct) + Cc Ct, Af At
            let px = textured(ctx, GL_RGBA, &rgba, cf);
            let want = [
                mix(cf[0], cc[0], ct[0]),
                mix(cf[1], cc[1], ct[1]),
                mix(cf[2], cc[2], ct[2]),
                cf[3] * at,
            ];
            assert!(near(px, want), "BLEND RGBA {px:?} want {want:?}");
            let px = textured(ctx, GL_LUMINANCE, &[64], cf); // Cf (1 - Lt) + Cc Lt, Af
            let want = [
                mix(cf[0], cc[0], q),
                mix(cf[1], cc[1], q),
                mix(cf[2], cc[2], q),
                cf[3],
            ];
            assert!(near(px, want), "BLEND LUMINANCE {px:?} want {want:?}");
            let px = textured(ctx, GL_ALPHA, &[128], cf); // Cf, Af At
            assert!(
                near(px, [cf[0], cf[1], cf[2], cf[3] * h]),
                "BLEND ALPHA {px:?}"
            );

            env(ctx, GL_ADD); // GL 1.3 table 3.23, RGBA: Cf + Ct (clamped), Af At
            let px = textured(ctx, GL_RGBA, &rgba, cf);
            let want = [
                (cf[0] + ct[0]).min(1.),
                (cf[1] + ct[1]).min(1.),
                1.,
                cf[3] * at,
            ];
            assert!(near(px, want), "ADD RGBA {px:?} want {want:?}");
            let px = textured(ctx, GL_LUMINANCE, &[64], cf); // Cf + Lt, Af
            let want = [cf[0] + q, (cf[1] + q).min(1.), 1., cf[3]];
            assert!(near(px, want), "ADD LUMINANCE {px:?} want {want:?}");
        },
    );
}

/// 3.8.5 and 6.1.3: the mode and color are queried back (the color clamped to [0, 1] when
/// specified, and as integers by 6.1.2's conversion); a bad target, pname or mode is
/// GL_INVALID_ENUM and changes nothing (2.5); GL_TEXTURE_BIT saves and restores both (6.1.12,
/// table 6.13); they compile into display lists with the values read at compile time (5.4).
#[test]
fn texture_environment_state() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::texture_environment_state"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            let p = SCRATCH + 0x300;
            let q = SCRATCH + 0x400;
            let mode = |ctx: &mut Context| {
                glGetTexEnviv(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, q);
                ctx.memory.read::<i32>(q) as u32
            };
            let color = |ctx: &mut Context| {
                glGetTexEnvfv(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR, q);
                (0..4)
                    .map(|i| ctx.memory.read::<f32>(q + 4 * i))
                    .collect::<Vec<f32>>()
            };
            assert_eq!(mode(ctx), GL_MODULATE);
            assert_eq!(color(ctx), [0., 0., 0., 0.]);
            glGetTexEnvfv(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, q);
            assert_eq!(ctx.memory.read::<f32>(q), GL_MODULATE as f32);

            glTexEnvf(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_DECAL as f32);
            assert_eq!(mode(ctx), GL_DECAL);
            glTexEnvi(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_BLEND as i32);
            assert_eq!(mode(ctx), GL_BLEND);
            put::<i32>(ctx, p, &[GL_REPLACE as i32]);
            glTexEnviv(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, p);
            assert_eq!(mode(ctx), GL_REPLACE);
            put::<f32>(ctx, p, &[GL_MODULATE as f32]);
            glTexEnvfv(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, p);
            assert_eq!(mode(ctx), GL_MODULATE);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);

            // Clamped when specified.
            put::<f32>(ctx, p, &[-1., 0.25, 2., 0.5]);
            glTexEnvfv(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR, p);
            assert_eq!(color(ctx), [0., 0.25, 1., 0.5]);
            // Integers by table 2.6: the most positive is 1.0, 0 is (2*0 + 1) / (2^32 - 2) ~ 0.
            put::<i32>(ctx, p, &[i32::MAX, 0, i32::MAX, -1]);
            glTexEnviv(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR, p);
            let c = color(ctx);
            assert!(close(&c, &[1., 0., 1., 0.]), "{c:?}");
            glGetTexEnviv(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR, q);
            assert_eq!(ctx.memory.read::<i32>(q), i32::MAX);
            assert_eq!(ctx.memory.read::<i32>(q + 4), 0);

            // Errors: nothing changes.
            glTexEnvi(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, 0x1234);
            assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
            glTexEnvi(ctx, 0x1234, GL_TEXTURE_ENV_MODE, GL_DECAL as i32);
            assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
            glTexEnvi(ctx, GL_TEXTURE_ENV, 0x1234, GL_DECAL as i32);
            assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
            assert_eq!(mode(ctx), GL_MODULATE);
            ctx.memory.write::<i32>(q, 7);
            glGetTexEnviv(ctx, 0x1234, GL_TEXTURE_ENV_MODE, q);
            assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
            assert_eq!(ctx.memory.read::<i32>(q), 7);
            // Inside glBegin/glEnd: GL_INVALID_OPERATION (2.6.3).
            glBegin(ctx, GL_TRIANGLES);
            glTexEnvi(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_DECAL as i32);
            glEnd(ctx);
            assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
            assert_eq!(mode(ctx), GL_MODULATE);

            // GL_TEXTURE_BIT.
            const GL_TEXTURE_BIT: u32 = 0x40000;
            glPushAttrib(ctx, GL_TEXTURE_BIT);
            glTexEnvi(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_DECAL as i32);
            put::<f32>(ctx, p, &[1., 1., 1., 1.]);
            glTexEnvfv(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR, p);
            glPopAttrib(ctx);
            assert_eq!(mode(ctx), GL_MODULATE);
            assert!(close(&color(ctx), &[1., 0., 1., 0.]));

            // Display lists keep the values read at compile time.
            put::<f32>(ctx, p, &[0.5, 0.5, 0.5, 0.5]);
            glNewList(ctx, 1, GL_COMPILE);
            glTexEnvfv(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_COLOR, p);
            glTexEnvi(ctx, GL_TEXTURE_ENV, GL_TEXTURE_ENV_MODE, GL_BLEND as i32);
            glEndList(ctx);
            assert_eq!(mode(ctx), GL_MODULATE);
            put::<f32>(ctx, p, &[0., 0., 0., 0.]);
            glCallList(ctx, 1);
            assert_eq!(mode(ctx), GL_BLEND);
            assert_eq!(color(ctx), [0.5, 0.5, 0.5, 0.5]);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
        },
    );
}

/// 6.1.3, table 6.15: each level's width, height (border included), border and internal
/// format as specified, and the component sizes of its base format (3.8.1, table 3.15); no
/// image gives zeros and Mesa's GL_RGBA. GL_PROXY_TEXTURE_2D sizes an image without storing it,
/// a too large one setting every value to 0 (3.8.1). A bad target or pname is GL_INVALID_ENUM,
/// a level outside [0, log2(GL_MAX_TEXTURE_SIZE)] GL_INVALID_VALUE (Mesa: main/texparam.c).
#[test]
fn texture_level_parameters() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::texture_level_parameters"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            const GL_TEXTURE_2D: u32 = 0x0de1;
            const GL_PROXY_TEXTURE_2D: u32 = 0x8064;
            const GL_UNSIGNED_BYTE: u32 = 0x1401;
            const GL_RGB: u32 = 0x1907;
            const GL_RGBA: u32 = 0x1908;
            const GL_RGB8: i32 = 0x8051;
            const GL_LUMINANCE_ALPHA: u32 = 0x190a;
            const WIDTH: u32 = 0x1000;
            const HEIGHT: u32 = 0x1001;
            const INTERNAL: u32 = 0x1003;
            const BORDER: u32 = 0x1005;
            const RED: u32 = 0x805c;
            const ALPHA: u32 = 0x805f;
            const LUM: u32 = 0x8060;
            let q = SCRATCH + 0x400;
            let get_param = |ctx: &mut Context, target: u32, level: i32, pname: u32| {
                ctx.memory.write::<i32>(q, -7);
                glGetTexLevelParameteriv(ctx, target, level, pname, q);
                ctx.memory.read::<i32>(q)
            };
            glBindTexture(ctx, GL_TEXTURE_2D, 3);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, WIDTH), 0);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, INTERNAL), GL_RGBA as i32);
            let p = SCRATCH + 0x800;
            glTexImage2D(
                ctx,
                GL_TEXTURE_2D,
                0,
                GL_RGB8,
                8,
                4,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                p,
            );
            glTexImage2D(
                ctx,
                GL_TEXTURE_2D,
                1,
                2,
                4,
                2,
                0,
                GL_LUMINANCE_ALPHA,
                GL_UNSIGNED_BYTE,
                p,
            );
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, WIDTH), 8);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, HEIGHT), 4);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, BORDER), 0);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, INTERNAL), GL_RGB8);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, RED), 8);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, ALPHA), 0); // RGB has no alpha
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, LUM), 0);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 1, WIDTH), 4);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 1, INTERNAL), 2);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 1, RED), 0);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 1, LUM), 8);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 1, ALPHA), 8);
            glGetTexLevelParameterfv(ctx, GL_TEXTURE_2D, 0, WIDTH, q);
            assert_eq!(ctx.memory.read::<f32>(q), 8.);
            // Another texture's levels are its own; deleting one forgets them.
            glBindTexture(ctx, GL_TEXTURE_2D, 4);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, WIDTH), 0);
            glBindTexture(ctx, GL_TEXTURE_2D, 3);
            put::<u32>(ctx, SCRATCH + 0x300, &[3]);
            glDeleteTextures(ctx, 1, SCRATCH + 0x300);
            glBindTexture(ctx, GL_TEXTURE_2D, 3);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, WIDTH), 0);

            // The proxy: sized, not stored in the bound texture.
            glTexImage2D(
                ctx,
                GL_PROXY_TEXTURE_2D,
                0,
                GL_RGB as i32,
                64,
                32,
                0,
                GL_RGB,
                GL_UNSIGNED_BYTE,
                0,
            );
            assert_eq!(get_param(ctx, GL_PROXY_TEXTURE_2D, 0, WIDTH), 64);
            assert_eq!(get_param(ctx, GL_PROXY_TEXTURE_2D, 0, HEIGHT), 32);
            assert_eq!(
                get_param(ctx, GL_PROXY_TEXTURE_2D, 0, INTERNAL),
                GL_RGB as i32
            );
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, WIDTH), 0);
            glTexImage2D(
                ctx,
                GL_PROXY_TEXTURE_2D,
                0,
                GL_RGB as i32,
                1 << 20,
                32,
                0,
                GL_RGB,
                GL_UNSIGNED_BYTE,
                0,
            );
            assert_eq!(get_param(ctx, GL_PROXY_TEXTURE_2D, 0, WIDTH), 0);
            assert_eq!(get_param(ctx, GL_PROXY_TEXTURE_2D, 0, HEIGHT), 0);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);

            // Errors write nothing.
            assert_eq!(get_param(ctx, 0x1234, 0, WIDTH), -7);
            assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 0, 0x1234), -7);
            assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, -1, WIDTH), -7);
            assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
            assert_eq!(get_param(ctx, GL_TEXTURE_2D, 12, WIDTH), -7);
            assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
        },
    );
}

/// GL 1.1 spec 2.8: glArrayElement(i) is glColor, glTexCoord and (last) glVertex of the
/// enabled arrays' element i, so the current color and texture coordinates become the
/// element's, a disabled array is not read and a disabled vertex array emits no vertex (Mesa:
/// main/api_arrayelt.c).
#[test]
fn array_element_sets_the_current_attributes() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::array_element_sets_the_current_attributes"
        ),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            const GL_FLOAT: u32 = 0x1406;
            const GL_VERTEX_ARRAY: u32 = 0x8074;
            const GL_COLOR_ARRAY: u32 = 0x8076;
            const GL_TEXTURE_COORD_ARRAY: u32 = 0x8078;
            let (pos, col, tex) = (SCRATCH + 0x100, SCRATCH + 0x200, SCRATCH + 0x300);
            put::<f32>(
                ctx,
                pos,
                &[-1., -1., 0., 1., -1., 0., 1., 1., 0., -1., 1., 0.],
            );
            put::<f32>(
                ctx,
                col,
                &[0., 0., 0., 0.5, 0.25, 1., 0., 1., 0., 0., 0., 1.],
            );
            put::<f32>(ctx, tex, &[0., 0., 0.75, 0.5, 0., 0., 0., 0.]);
            glVertexPointer(ctx, 3, GL_FLOAT, 0, pos);
            glColorPointer(ctx, 3, GL_FLOAT, 0, col);
            glTexCoordPointer(ctx, 2, GL_FLOAT, 0, tex);
            glColor4f(ctx, 0.1, 0.2, 0.3, 0.4);
            glTexCoord4f(ctx, 9., 9., 9., 9.);
            // Disabled arrays leave the current values.
            glArrayElement(ctx, 1);
            assert!(
                close(&color(ctx), &[0.1, 0.2, 0.3, 0.4]),
                "{:?}",
                color(ctx)
            );
            glEnableClientState(ctx, GL_COLOR_ARRAY);
            glEnableClientState(ctx, GL_TEXTURE_COORD_ARRAY);
            glArrayElement(ctx, 1);
            // A 3-component color array: alpha 1; 2-component coordinates: r 0, q 1.
            assert!(close(&color(ctx), &[0.5, 0.25, 1., 1.]), "{:?}", color(ctx));
            assert_eq!(
                floats(ctx, GL_CURRENT_TEXTURE_COORDS, 4),
                [0.75, 0.5, 0., 1.]
            );
            // With the vertex array disabled no vertex is emitted: a quad of glArrayElement draws
            // nothing; enabled, it covers the viewport in the 4th element's color (smooth shading
            // mixes them, so the center isn't the clear color).
            glDisableClientState(ctx, GL_TEXTURE_COORD_ARRAY);
            clear(ctx, [0., 0., 0., 0.]);
            glBegin(ctx, GL_QUADS);
            for i in 0..4 {
                glArrayElement(ctx, i);
            }
            glEnd(ctx);
            assert_eq!(center(), [0, 0, 0, 0]);
            glEnableClientState(ctx, GL_VERTEX_ARRAY);
            glBegin(ctx, GL_QUADS);
            for i in 0..4 {
                glArrayElement(ctx, i);
            }
            glEnd(ctx);
            assert_ne!(center(), [0, 0, 0, 0]);
            assert!(close(&color(ctx), &[0., 0., 1., 1.]), "{:?}", color(ctx));
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
        },
    );
}

/// 2.9.2: glFrustum with near or far <= 0, near == far, left == right or bottom == top, and
/// glOrtho with left == right, bottom == top or near == far, are GL_INVALID_VALUE and leave the
/// matrix (Mesa: main/matrix.c matrix_frustum, matrix_ortho).
#[test]
fn frustum_and_ortho_reject_degenerate_volumes() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::frustum_and_ortho_reject_degenerate_volumes"
        ),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            let m = |ctx: &mut Context| floats(ctx, GL_MODELVIEW_MATRIX, 16);
            let id = m(ctx);
            for (l, r, b, t, n, f) in [
                (-1., 1., -1., 1., 0., 10.),
                (-1., 1., -1., 1., 1., -10.),
                (-1., 1., -1., 1., 2., 2.),
                (1., 1., -1., 1., 1., 10.),
                (-1., 1., 2., 2., 1., 10.),
            ] {
                glFrustum(ctx, l, r, b, t, n, f);
                assert_eq!(
                    glGetError(ctx),
                    GL_INVALID_VALUE,
                    "frustum {l} {r} {b} {t} {n} {f}"
                );
            }
            for (l, r, b, t, n, f) in [
                (1., 1., -1., 1., -1., 1.),
                (-1., 1., 0., 0., -1., 1.),
                (-1., 1., -1., 1., 3., 3.),
            ] {
                glOrtho(ctx, l, r, b, t, n, f);
                assert_eq!(
                    glGetError(ctx),
                    GL_INVALID_VALUE,
                    "ortho {l} {r} {b} {t} {n} {f}"
                );
            }
            assert_eq!(m(ctx), id);
            // A negative near plane is fine for glOrtho.
            glOrtho(ctx, -1., 1., -1., 1., -1., 1.);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
        },
    );
}

/// 3.8.1: an internal format outside tables 3.15/3.16 is GL_INVALID_VALUE and specifies no
/// image; glTexParameterf in a GL_COMPILE_AND_EXECUTE list is recorded once (5.4).
#[test]
fn tex_image_internal_format_and_tex_parameterf_in_lists() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::tex_image_internal_format_and_tex_parameterf_in_lists"
        ),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            const GL_TEXTURE_2D: u32 = 0x0de1;
            const GL_RGBA: u32 = 0x1908;
            const GL_UNSIGNED_BYTE: u32 = 0x1401;
            const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
            const GL_NEAREST: f32 = 0x2600 as f32;
            glBindTexture(ctx, GL_TEXTURE_2D, 5);
            glTexImage2D(
                ctx,
                GL_TEXTURE_2D,
                0,
                0x1234,
                2,
                2,
                0,
                GL_RGBA,
                GL_UNSIGNED_BYTE,
                SCRATCH,
            );
            assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
            glGetTexLevelParameteriv(ctx, GL_TEXTURE_2D, 0, 0x1000, SCRATCH + 0x100);
            assert_eq!(ctx.memory.read::<i32>(SCRATCH + 0x100), 0);
            glNewList(ctx, 7, GL_COMPILE_AND_EXECUTE);
            glTexParameterf(ctx, GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            glEndList(ctx);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
            let n = super::list::len(7);
            assert_eq!(n, Some(1));
        },
    );
}

/// GL 1.1 table 4.7: glHint takes the five GL 1.1 targets and GL_DONT_CARE, GL_FASTEST or
/// GL_NICEST, else GL_INVALID_ENUM and nothing changes (Mesa: main/hint.c _mesa_Hint).
/// glGet(GL_STENCIL_REF) is the reference clamped to [0, 2^s - 1], s = 8 here (Mesa:
/// main/stencil.h _mesa_get_stencil_ref).
#[test]
fn hint_enums_and_stencil_ref_clamp() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::hint_enums_and_stencil_ref_clamp"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            const GL_FOG_HINT: u32 = 0x0c54;
            const GL_NICEST: u32 = 0x1102;
            const GL_DONT_CARE: u32 = 0x1100;
            assert_eq!(ints(ctx, GL_FOG_HINT, 1), [GL_DONT_CARE as i32]);
            glHint(ctx, GL_FOG_HINT, GL_NICEST);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
            assert_eq!(ints(ctx, GL_FOG_HINT, 1), [GL_NICEST as i32]);
            glHint(ctx, GL_FOG_HINT, 0x1234);
            assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
            glHint(ctx, 0x1234, GL_NICEST);
            assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
            assert_eq!(ints(ctx, GL_FOG_HINT, 1), [GL_NICEST as i32]);
            const GL_ALWAYS: u32 = 0x0207;
            const GL_STENCIL_REF: u32 = 0x0b97;
            glStencilFunc(ctx, GL_ALWAYS, 300, 0xff);
            assert_eq!(ints(ctx, GL_STENCIL_REF, 1), [255]);
            glStencilFunc(ctx, GL_ALWAYS, -5i32 as _, 0xff);
            assert_eq!(ints(ctx, GL_STENCIL_REF, 1), [0]);
        },
    );
}

/// Wine dlls/opengl32/tests/opengl.c test_sharelists, ported: each context keeps its own state
/// across wglMakeCurrent; a new context has its own share group; wglShareLists gives the
/// destination the source's objects (textures and display lists) unless the destination's
/// were modified, even if deleted since; deleting a group's last context frees it, so a new
/// context's names start again at 1. wglShareLists(NULL, NULL) and wglMakeCurrent(NULL, NULL)
/// with none current fail.
// provenance: wine-data dlls/opengl32/tests/opengl.c test_sharelists (LGPL-2.1-or-later)
#[test]
fn contexts_and_share_groups() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::contexts_and_share_groups"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            const GL_TEXTURE_2D: u32 = 0x0de1;
            const GL_VIEWPORT: u32 = 0x0ba2;
            const GL_DEPTH_FUNC: u32 = 0x0b74;
            const GL_COLOR_CLEAR_VALUE: u32 = 0x0c22;
            const GL_LESS: u32 = 0x0201;
            const GL_GREATER: u32 = 0x0204;
            let hdc = memory_dc(ctx);
            assert!(!wglShareLists(ctx, 0, 0));
            assert!(!wglMakeCurrent(ctx, 0, 0));
            let (source, dest) = (wglCreateContext(ctx, hdc), wglCreateContext(ctx, hdc));
            assert!(source != 0 && dest != 0 && source != dest);
            assert_eq!(wglGetCurrentContext(ctx), 0);

            assert!(wglMakeCurrent(ctx, hdc, source));
            assert_eq!(wglGetCurrentContext(ctx), source);
            glViewport(ctx, 0, 0, 256, 256);
            glDepthFunc(ctx, GL_LESS);
            glClearColor(ctx, 0.1, 0.2, 0.3, 1.0);
            assert!(wglMakeCurrent(ctx, hdc, dest));
            glViewport(ctx, 0, 0, 128, 128);
            glDepthFunc(ctx, GL_GREATER);
            glClearColor(ctx, 0.3, 0.2, 0.1, 1.0);

            assert!(wglMakeCurrent(ctx, hdc, source));
            assert_eq!(ints(ctx, GL_VIEWPORT, 4), [0, 0, 256, 256]);
            assert_eq!(ints(ctx, GL_DEPTH_FUNC, 1), [GL_LESS as i32]);
            assert_eq!(floats(ctx, GL_COLOR_CLEAR_VALUE, 4), [0.1, 0.2, 0.3, 1.0]);
            assert!(wglMakeCurrent(ctx, hdc, dest));
            assert_eq!(ints(ctx, GL_VIEWPORT, 4), [0, 0, 128, 128]);
            assert_eq!(ints(ctx, GL_DEPTH_FUNC, 1), [GL_GREATER as i32]);
            assert_eq!(floats(ctx, GL_COLOR_CLEAR_VALUE, 4), [0.3, 0.2, 0.1, 1.0]);
            assert!(wglMakeCurrent(ctx, 0, 0));
            assert_eq!(wglGetCurrentContext(ctx), 0);
            assert!(wglDeleteContext(ctx, source));
            assert!(wglDeleteContext(ctx, dest));
            assert!(!wglDeleteContext(ctx, dest));

            // The object part, for textures and display lists.
            let names = SCRATCH + 0x100;
            let new_texture = |ctx: &mut Context| {
                glGenTextures(ctx, 1, names);
                let t = ctx.memory.read::<u32>(names);
                glBindTexture(ctx, GL_TEXTURE_2D, t);
                t
            };
            let (c1, c2, c3) = (
                wglCreateContext(ctx, hdc),
                wglCreateContext(ctx, hdc),
                wglCreateContext(ctx, hdc),
            );
            assert!(wglMakeCurrent(ctx, hdc, c1));
            assert_eq!(glIsTexture(ctx, 1), 0);
            assert_eq!(glIsList(ctx, 1), 0);
            assert_eq!(new_texture(ctx), 1);
            assert_eq!(glGenLists(ctx, 1), 1);
            assert_eq!(glIsTexture(ctx, 1), 1);
            assert_eq!(glIsList(ctx, 1), 1);
            assert!(wglShareLists(ctx, c1, c2));
            assert_eq!(glIsTexture(ctx, 1), 1);
            assert!(wglMakeCurrent(ctx, hdc, c2));
            assert_eq!(glIsTexture(ctx, 1), 1);
            assert_eq!(glIsList(ctx, 1), 1);
            assert!(wglMakeCurrent(ctx, hdc, c3));
            assert_eq!(glIsTexture(ctx, 1), 0);
            assert_eq!(glIsList(ctx, 1), 0);
            assert!(wglShareLists(ctx, c1, c3));
            assert_eq!(glIsTexture(ctx, 1), 1);
            assert_eq!(glIsList(ctx, 1), 1);
            assert!(wglDeleteContext(ctx, c1));

            // A new context's group: its own names, from 1; a modified group can't be replaced.
            let c1 = wglCreateContext(ctx, hdc);
            assert!(wglMakeCurrent(ctx, hdc, c1));
            assert_eq!(glIsTexture(ctx, 1), 0);
            assert_eq!(new_texture(ctx), 1);
            let t2 = new_texture(ctx);
            glDeleteTextures(ctx, 1, names);
            assert_eq!(glIsTexture(ctx, t2), 0);
            assert!(!wglShareLists(ctx, c1, c3));
            assert!(!wglShareLists(ctx, c2, c1));
            // Refused for a modified destination even when it shares the source's lists (wgl.c's
            // modified check comes first).
            assert!(!wglShareLists(ctx, c1, c1));
            assert!(wglMakeCurrent(ctx, hdc, c2));
            assert_eq!(glIsTexture(ctx, 1), 1);
            // Objects made in a shared group are seen by every context in it.
            // (GL 1.1 spec 3.8.8: any name not in use; Wine's test allows that it isn't the next.)
            let t = new_texture(ctx);
            assert_ne!(t, 1);
            assert!(wglMakeCurrent(ctx, hdc, c3));
            assert_eq!(glIsTexture(ctx, t), 1);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
            for c in [c1, c2, c3] {
                assert!(wglDeleteContext(ctx, c));
            }
            assert_eq!(wglGetCurrentContext(ctx), 0);
        },
    );
}

/// GL 1.1 spec 2.13 and tables 6.9/6.10: the lighting state's initial values, glLight's
/// position transformed by the modelview matrix and its spot direction by the matrix's upper
/// left 3x3, the integer forms' conversions (table 2.6 in, 6.1.2 out), glLightModel and
/// glMaterial (allowed between glBegin and glEnd), GL_COLOR_MATERIAL tracking the current
/// color (2.13.3), GL_LIGHTING_BIT and display lists; errors as Mesa main/light.c gives them.
#[test]
fn lighting_state() {
    crate::test_util::in_own_process(concat!(module_path!(), "::lighting_state"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        const GL_LIGHT0: u32 = 0x4000;
        const GL_LIGHT1: u32 = 0x4001;
        const GL_AMBIENT: u32 = 0x1200;
        const GL_DIFFUSE: u32 = 0x1201;
        const GL_SPECULAR: u32 = 0x1202;
        const GL_POSITION: u32 = 0x1203;
        const GL_SPOT_DIRECTION: u32 = 0x1204;
        const GL_SPOT_EXPONENT: u32 = 0x1205;
        const GL_SPOT_CUTOFF: u32 = 0x1206;
        const GL_CONSTANT_ATTENUATION: u32 = 0x1207;
        const GL_EMISSION: u32 = 0x1600;
        const GL_SHININESS: u32 = 0x1601;
        const GL_AMBIENT_AND_DIFFUSE: u32 = 0x1602;
        const GL_COLOR_INDEXES: u32 = 0x1603;
        const GL_FRONT: u32 = 0x0404;
        const GL_BACK: u32 = 0x0405;
        const GL_FRONT_AND_BACK: u32 = 0x0408;
        const GL_LIGHT_MODEL_TWO_SIDE: u32 = 0x0b52;
        const GL_LIGHT_MODEL_AMBIENT: u32 = 0x0b53;
        const GL_COLOR_MATERIAL: u32 = 0x0b57;
        const GL_LIGHTING_BIT: u32 = 0x40;
        let q = SCRATCH + 0x400;
        let p = SCRATCH + 0x300;
        let light = |ctx: &mut Context, l: u32, pname: u32, n: u32| {
            glGetLightfv(ctx, l, pname, q);
            (0..n)
                .map(|i| ctx.memory.read::<f32>(q + 4 * i))
                .collect::<Vec<f32>>()
        };
        let mat = |ctx: &mut Context, face: u32, pname: u32, n: u32| {
            glGetMaterialfv(ctx, face, pname, q);
            (0..n)
                .map(|i| ctx.memory.read::<f32>(q + 4 * i))
                .collect::<Vec<f32>>()
        };
        // Table 6.9.
        assert_eq!(light(ctx, GL_LIGHT0, GL_AMBIENT, 4), [0., 0., 0., 1.]);
        assert_eq!(light(ctx, GL_LIGHT0, GL_DIFFUSE, 4), [1., 1., 1., 1.]);
        assert_eq!(light(ctx, GL_LIGHT1, GL_DIFFUSE, 4), [0., 0., 0., 1.]);
        assert_eq!(light(ctx, GL_LIGHT1, GL_SPECULAR, 4), [0., 0., 0., 1.]);
        assert_eq!(light(ctx, GL_LIGHT0, GL_POSITION, 4), [0., 0., 1., 0.]);
        assert_eq!(light(ctx, GL_LIGHT0, GL_SPOT_DIRECTION, 3), [0., 0., -1.]);
        assert_eq!(light(ctx, GL_LIGHT0, GL_SPOT_CUTOFF, 1), [180.]);
        assert_eq!(light(ctx, GL_LIGHT0, GL_CONSTANT_ATTENUATION, 1), [1.]);
        assert_eq!(floats(ctx, GL_LIGHT_MODEL_AMBIENT, 4), [0.2, 0.2, 0.2, 1.0]);
        assert_eq!(ints(ctx, GL_LIGHT_MODEL_TWO_SIDE, 1), [0]);
        assert_eq!(ints(ctx, 0x0d31, 1), [8]); // GL_MAX_LIGHTS
        // Table 6.10.
        assert_eq!(mat(ctx, GL_FRONT, GL_AMBIENT, 4), [0.2, 0.2, 0.2, 1.]);
        assert_eq!(mat(ctx, GL_BACK, GL_DIFFUSE, 4), [0.8, 0.8, 0.8, 1.]);
        assert_eq!(mat(ctx, GL_FRONT, GL_EMISSION, 4), [0., 0., 0., 1.]);
        assert_eq!(mat(ctx, GL_FRONT, GL_COLOR_INDEXES, 3), [0., 1., 1.]);

        // Position and direction in eye coordinates, by the modelview matrix of the time.
        glTranslatef(ctx, 1., 2., 3.);
        put::<f32>(ctx, p, &[1., 1., 1., 1.]);
        glLightfv(ctx, GL_LIGHT1, GL_POSITION, p);
        assert_eq!(light(ctx, GL_LIGHT1, GL_POSITION, 4), [2., 3., 4., 1.]);
        put::<f32>(ctx, p, &[1., 0., 0., 0.]);
        glLightfv(ctx, GL_LIGHT1, GL_POSITION, p); // a direction: w 0, not translated
        assert_eq!(light(ctx, GL_LIGHT1, GL_POSITION, 4), [1., 0., 0., 0.]);
        glLoadIdentity(ctx);
        glRotatef(ctx, 90., 0., 0., 1.); // x -> y
        put::<f32>(ctx, p, &[1., 0., 0.]);
        glLightfv(ctx, GL_LIGHT1, GL_SPOT_DIRECTION, p);
        let d = light(ctx, GL_LIGHT1, GL_SPOT_DIRECTION, 3);
        assert!(close(&d, &[0., 1., 0.]), "{d:?}");
        glLoadIdentity(ctx);

        // Integer forms.
        put::<i32>(ctx, p, &[i32::MAX, 0, i32::MAX, i32::MAX]);
        glLightiv(ctx, GL_LIGHT1, GL_AMBIENT, p);
        assert!(close(
            &light(ctx, GL_LIGHT1, GL_AMBIENT, 4),
            &[1., 0., 1., 1.]
        ));
        glGetLightiv(ctx, GL_LIGHT1, GL_AMBIENT, q);
        assert_eq!(ctx.memory.read::<i32>(q), i32::MAX);
        glLighti(ctx, GL_LIGHT1, GL_SPOT_EXPONENT, 7);
        assert_eq!(light(ctx, GL_LIGHT1, GL_SPOT_EXPONENT, 1), [7.]);
        glLightf(ctx, GL_LIGHT1, GL_SPOT_CUTOFF, 45.5);
        glGetLightiv(ctx, GL_LIGHT1, GL_SPOT_CUTOFF, q);
        assert_eq!(ctx.memory.read::<i32>(q), 45);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);

        // Errors: nothing changes.
        for (l, pname, v, err) in [
            (0x4008, GL_SPOT_EXPONENT, 1., GL_INVALID_ENUM),
            (GL_LIGHT1, 0x1234, 1., GL_INVALID_ENUM),
            (GL_LIGHT1, GL_SPOT_EXPONENT, 129., GL_INVALID_VALUE),
            (GL_LIGHT1, GL_SPOT_EXPONENT, -1., GL_INVALID_VALUE),
            (GL_LIGHT1, GL_SPOT_CUTOFF, 91., GL_INVALID_VALUE),
            (GL_LIGHT1, GL_CONSTANT_ATTENUATION, -0.5, GL_INVALID_VALUE),
        ] {
            glLightf(ctx, l, pname, v);
            assert_eq!(glGetError(ctx), err, "{l:#x} {pname:#x} {v}");
        }
        glLightf(ctx, GL_LIGHT1, GL_SPOT_CUTOFF, 180.);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        assert_eq!(light(ctx, GL_LIGHT1, GL_SPOT_EXPONENT, 1), [7.]);

        // glLightModel.
        put::<f32>(ctx, p, &[0., 1., 0., 1.]);
        glLightModelfv(ctx, GL_LIGHT_MODEL_AMBIENT, p);
        glLightModeli(ctx, GL_LIGHT_MODEL_TWO_SIDE, 1);
        assert_eq!(floats(ctx, GL_LIGHT_MODEL_AMBIENT, 4), [0., 1., 0., 1.]);
        assert_eq!(ints(ctx, GL_LIGHT_MODEL_TWO_SIDE, 1), [1]);
        glLightModelf(ctx, 0x1234, 1.);
        assert_eq!(glGetError(ctx), GL_INVALID_ENUM);

        // glMaterial: both faces, between glBegin and glEnd too; shininess limits.
        put::<f32>(ctx, p, &[0.5, 0.25, 0.125, 1.]);
        glBegin(ctx, GL_TRIANGLES);
        glMaterialfv(ctx, GL_FRONT_AND_BACK, GL_AMBIENT_AND_DIFFUSE, p);
        glEnd(ctx);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
        assert_eq!(mat(ctx, GL_BACK, GL_AMBIENT, 4), [0.5, 0.25, 0.125, 1.]);
        assert_eq!(mat(ctx, GL_FRONT, GL_DIFFUSE, 4), [0.5, 0.25, 0.125, 1.]);
        glMateriali(ctx, GL_FRONT, GL_SHININESS, 64);
        assert_eq!(mat(ctx, GL_FRONT, GL_SHININESS, 1), [64.]);
        assert_eq!(mat(ctx, GL_BACK, GL_SHININESS, 1), [0.]);
        glMaterialf(ctx, GL_FRONT, GL_SHININESS, 129.);
        assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
        glMaterialf(ctx, 0x1234, GL_SHININESS, 1.);
        assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
        glGetMaterialfv(ctx, GL_FRONT_AND_BACK, GL_AMBIENT, q);
        assert_eq!(glGetError(ctx), GL_INVALID_ENUM);
        put::<i32>(ctx, p, &[i32::MAX, 0, 0, i32::MAX]);
        glMaterialiv(ctx, GL_FRONT, GL_EMISSION, p);
        glGetMaterialiv(ctx, GL_FRONT, GL_EMISSION, q);
        assert_eq!(ctx.memory.read::<i32>(q), i32::MAX);

        // GL_COLOR_MATERIAL: the named parameters follow the current color, and keep it after.
        glColorMaterial(ctx, GL_FRONT, GL_SPECULAR);
        assert_eq!(ints(ctx, 0x0b55, 1), [GL_FRONT as i32]); // GL_COLOR_MATERIAL_FACE
        assert_eq!(ints(ctx, 0x0b56, 1), [GL_SPECULAR as i32]); // GL_COLOR_MATERIAL_PARAMETER
        glEnable(ctx, GL_COLOR_MATERIAL);
        glColor4f(ctx, 0.25, 0.5, 0.75, 1.);
        assert_eq!(mat(ctx, GL_FRONT, GL_SPECULAR, 4), [0.25, 0.5, 0.75, 1.]);
        assert_eq!(mat(ctx, GL_BACK, GL_SPECULAR, 4), [0., 0., 0., 1.]);
        glDisable(ctx, GL_COLOR_MATERIAL);
        glColor4f(ctx, 1., 1., 1., 1.);
        assert_eq!(mat(ctx, GL_FRONT, GL_SPECULAR, 4), [0.25, 0.5, 0.75, 1.]);
        glColorMaterial(ctx, GL_FRONT, 0x1234);
        assert_eq!(glGetError(ctx), GL_INVALID_ENUM);

        // GL_LIGHTING_BIT saves and restores it; display lists keep values read at compile time.
        glPushAttrib(ctx, GL_LIGHTING_BIT);
        glLightModeli(ctx, GL_LIGHT_MODEL_TWO_SIDE, 0);
        glLightf(ctx, GL_LIGHT0, GL_SPOT_EXPONENT, 3.);
        glPopAttrib(ctx);
        assert_eq!(ints(ctx, GL_LIGHT_MODEL_TWO_SIDE, 1), [1]);
        assert_eq!(light(ctx, GL_LIGHT0, GL_SPOT_EXPONENT, 1), [0.]);
        put::<f32>(ctx, p, &[0.1, 0.2, 0.3, 0.4]);
        glNewList(ctx, 9, GL_COMPILE);
        glLightfv(ctx, GL_LIGHT0, GL_AMBIENT, p);
        glEndList(ctx);
        put::<f32>(ctx, p, &[0.; 4]);
        assert_eq!(light(ctx, GL_LIGHT0, GL_AMBIENT, 4), [0., 0., 0., 1.]);
        glCallList(ctx, 9);
        assert_eq!(light(ctx, GL_LIGHT0, GL_AMBIENT, 4), [0.1, 0.2, 0.3, 0.4]);
        assert_eq!(glGetError(ctx), GL_NO_ERROR);
    });
}

/// glReadPixels with a negative width or height is GL_INVALID_VALUE (GL 1.1 spec 4.3.2; Mesa
/// _mesa_ReadnPixelsARB); a destination past the program's memory writes nothing and fails
/// the call (guest::bad_pointer) instead of wrapping around. Internal formats host drivers
/// take under Wine (generic compressed, S3TC, sRGB; Mesa _mesa_base_tex_format) are accepted
/// and reported as given (6.1.3).
#[test]
fn read_pixels_errors_and_later_internal_formats() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::read_pixels_errors_and_later_internal_formats"
        ),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            const GL_RGBA: u32 = 0x1908;
            const GL_UNSIGNED_BYTE: u32 = 0x1401;
            const GL_TEXTURE_2D: u32 = 0x0de1;
            glReadPixels(ctx, 0, 0, -1, 1, GL_RGBA, GL_UNSIGNED_BYTE, SCRATCH);
            assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
            glReadPixels(ctx, 0, 0, 4, 4, GL_RGBA, GL_UNSIGNED_BYTE, u32::MAX - 8);
            assert_eq!(glGetError(ctx), GL_NO_ERROR);
            assert_eq!(ctx.memory.read::<u32>(0), 0); // nothing wrapped to the bottom of memory
            for internal in [0x83f1, 0x84ee, 0x8c43] {
                // GL_COMPRESSED_RGBA_S3TC_DXT1_EXT, GL_COMPRESSED_RGBA, GL_SRGB8_ALPHA8
                glTexImage2D(
                    ctx,
                    GL_TEXTURE_2D,
                    0,
                    internal,
                    2,
                    2,
                    0,
                    GL_RGBA,
                    GL_UNSIGNED_BYTE,
                    SCRATCH,
                );
                assert_eq!(glGetError(ctx), GL_NO_ERROR, "{internal:#x}");
                glGetTexLevelParameteriv(ctx, GL_TEXTURE_2D, 0, 0x1003, SCRATCH + 0x100);
                assert_eq!(ctx.memory.read::<i32>(SCRATCH + 0x100), internal);
            }
        },
    );
}

/// Wine dlls/opengl32/tests/opengl.c (wglCopyContext part of test_copy_context), ported:
/// the groups in the mask go from the source's state into the destination's; the current
/// context as the destination is ERROR_INVALID_HANDLE; the current context keeps its own.
// provenance: wine-data dlls/opengl32/tests/opengl.c test_copy_context (LGPL-2.1-or-later)
#[test]
fn copy_context() {
    crate::test_util::in_own_process(concat!(module_path!(), "::copy_context"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        const GL_DEPTH_TEST: u32 = 0x0b71;
        const GL_DEPTH_FUNC: u32 = 0x0b74;
        const GL_LESS: i32 = 0x0201;
        const GL_LEQUAL: u32 = 0x0203;
        const GL_GREATER: u32 = 0x0204;
        const GL_ENABLE_BIT: u32 = 0x2000;
        const GL_ALL_ATTRIB_BITS: u32 = 0xffff_ffff;
        let hdc = memory_dc(ctx);
        let c1 = wglCreateContext(ctx, hdc);
        assert!(wglMakeCurrent(ctx, hdc, c1));
        glEnable(ctx, GL_DEPTH_TEST);
        glDepthFunc(ctx, GL_GREATER);
        let c2 = wglCreateContext(ctx, hdc);
        assert!(wglCopyContext(ctx, c1, c2, GL_ENABLE_BIT));
        // The current context is unchanged.
        assert_eq!(glIsEnabled(ctx, GL_DEPTH_TEST), 1);
        assert_eq!(ints(ctx, GL_DEPTH_FUNC, 1), [GL_GREATER as i32]);
        assert!(wglMakeCurrent(ctx, hdc, c2));
        assert_eq!(glIsEnabled(ctx, GL_DEPTH_TEST), 1); // the enable group came
        assert_eq!(ints(ctx, GL_DEPTH_FUNC, 1), [GL_LESS]); // the depth group didn't
        glDepthFunc(ctx, GL_LEQUAL);
        assert!(!wglCopyContext(ctx, c1, c2, GL_ALL_ATTRIB_BITS));
        assert!(wglMakeCurrent(ctx, hdc, c1));
        assert!(wglCopyContext(ctx, c1, c2, GL_ALL_ATTRIB_BITS));
        assert!(wglMakeCurrent(ctx, hdc, c2));
        assert_eq!(glIsEnabled(ctx, GL_DEPTH_TEST), 1);
        assert_eq!(ints(ctx, GL_DEPTH_FUNC, 1), [GL_GREATER as i32]);
        assert!(wglMakeCurrent(ctx, 0, 0));
        assert!(wglDeleteContext(ctx, c1));
        assert!(wglDeleteContext(ctx, c2));
    });
}

/// Wine dlls/opengl32/wgl.c wglGetProcAddress: only what the current context supports. A GL
/// 1.x front context is GL 1.1 without extensions: a GL 1.5 function (glIsBuffer, test_sharelists'
/// OBJ_BUFFER probe), an unadvertised extension's and a GL 1.1 function (an opengl32 export)
/// are all NULL.
// provenance: wine-data dlls/opengl32/tests/opengl.c test_sharelists (LGPL-2.1-or-later)
#[test]
fn get_proc_address_in_a_gl11_context() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::get_proc_address_in_a_gl11_context"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            let name = SCRATCH + 0x100;
            // No context current: NULL even for a WGL extension (wgl.c:2341). (With one current the
            // WGL name resolves through the DLL export table, which unit tests don't load: Wine's
            // opengl.c:2678 checks that under conformance.sh.)
            put::<u8>(ctx, name, b"wglCreateContextAttribsARB\0");
            assert_eq!(wglGetProcAddress(ctx, name), 0);
            let hdc = memory_dc(ctx);
            let hglrc = wglCreateContext(ctx, hdc);
            assert!(wglMakeCurrent(ctx, hdc, hglrc));
            for n in [
                "glIsBuffer",
                "glActiveTextureARB",
                "glBindBuffer",
                "glClear",
            ] {
                put::<u8>(ctx, name, format!("{n}\0").as_bytes());
                assert_eq!(wglGetProcAddress(ctx, name), 0, "{n}");
            }
            assert!(wglMakeCurrent(ctx, 0, 0));
        },
    );
}

/// Wine win32u/dce.c release_dc keeps a released DC's window (NtUserWindowFromDC still maps
/// it) and tests/opengl.c:1155-1184 finds the DC invalid only once the window is destroyed: a
/// window DC given back with ReleaseDC still swaps and takes a context; after the window is
/// gone both fail with ERROR_INVALID_HANDLE. A DC without a pixel format takes no context
/// (ERROR_INVALID_PIXEL_FORMAT, win32u/opengl.c create_context / make_current), and a refused
/// wglMakeCurrent leaves the current context current (opengl.c:4589-4600).
// provenance: wine-data dlls/opengl32/tests/opengl.c test_setpixelformat (LGPL-2.1-or-later)
#[test]
fn released_window_dc_and_pixel_format_checks() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::released_window_dc_and_pixel_format_checks"
        ),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            let err = || crate::kernel32::last_error();
            crate::user32::create_host_window("dc", 64, 64);
            let hwnd = 0x2_0020;
            crate::user32::state().windows.borrow_mut().windows.insert(
                hwnd,
                crate::user32::WndInfo {
                    class: 0xc000,
                    wndproc: 0,
                    unicode: false,
                    style: 0,
                    ex_style: 0,
                    parent: 0,
                    owner: 0,
                    id: 0,
                    hinstance: 0,
                    userdata: 0,
                    extra: vec![],
                    rect: crate::RECT::default(),
                    visible: true,
                    style_hidden: false,
                    tid: 0,
                },
            );
            let h = crate::user32::HWND::from_raw(hwnd);
            let dc = crate::user32::GetDC(ctx, h).to_raw();

            // No pixel format yet.
            crate::kernel32::set_last_error(0xdeadbeef);
            assert_eq!(wglCreateContext(ctx, dc), 0);
            assert_eq!(err(), 2000);
            assert!(wglSetPixelFormat(ctx, dc, 1, 0));
            let hglrc = wglCreateContext(ctx, dc);
            assert_ne!(hglrc, 0);
            assert_eq!(
                crate::user32::ReleaseDC(ctx, h, crate::gdi32::HDC::from_raw(dc)),
                1
            );

            // Released, the DC still names its window.
            assert_eq!(wglGetPixelFormat(ctx, dc), 1);
            assert!(wglMakeCurrent(ctx, dc, hglrc));
            assert!(wglSwapBuffers(ctx, dc));
            assert_ne!(wglCreateContext(ctx, dc), 0);

            // A refused switch keeps the current context.
            let bare = bare_dc(ctx);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!wglMakeCurrent(ctx, bare, hglrc));
            assert_eq!(err(), 2000);
            assert_eq!(wglGetCurrentContext(ctx), hglrc);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!wglMakeCurrent(ctx, dc, 0xbad));
            assert_eq!(err(), 6);
            assert_eq!(wglGetCurrentContext(ctx), hglrc);

            // The window gone (DestroyWindow's removal; its WM_DESTROY needs a guest window
            // procedure), the DC is invalid.
            crate::user32::state()
                .windows
                .borrow_mut()
                .windows
                .remove(&hwnd);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!wglSwapBuffers(ctx, dc));
            assert_eq!(err(), 6);
            crate::kernel32::set_last_error(0xdeadbeef);
            assert!(!wglMakeCurrent(ctx, dc, hglrc));
            assert_eq!(err(), 6);
            assert!(wglMakeCurrent(ctx, 0, 0));
            // GetWindowDC of a handle that isn't a window: none.
            assert_eq!(crate::user32::GetWindowDC(ctx, h).to_raw(), 0);
        },
    );
}

/// Wine dlls/opengl32/tests/opengl.c test_setpixelformat, test_choosepixelformat and the
/// invalid-DC checks (opengl.c:1161-1184), ported to a memory DC: the formats are counted and
/// described, chosen by Wine's wglChoosePixelFormat rules (PFD_DEPTH_DONTCARE takes the least
/// depth; a flag no format has, or color index, finds none), set once (the same again
/// succeeds, another fails), and every call on a handle that isn't a DC fails with Wine's
/// errors.
// provenance: wine-data dlls/opengl32/tests/opengl.c test_setpixelformat (LGPL-2.1-or-later)
#[test]
fn pixel_formats() {
    crate::test_util::in_own_process(concat!(module_path!(), "::pixel_formats"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        const PFD_DOUBLEBUFFER: u32 = 0x1;
        const PFD_DRAW_TO_WINDOW: u32 = 0x4;
        const PFD_SUPPORT_OPENGL: u32 = 0x20;
        const PFD_DEPTH_DONTCARE: u32 = 0x2000_0000;
        let dc = bare_dc(ctx);
        let pfd = SCRATCH + 0x100;
        let desc = |ctx: &mut Context, flags: u32, ty: u8, color: u8, depth: u8| {
            for i in 0..40 {
                ctx.memory.write::<u8>(pfd + i, 0);
            }
            ctx.memory.write::<u16>(pfd, 40);
            ctx.memory.write::<u16>(pfd + 2, 1);
            ctx.memory.write::<u32>(pfd + 4, flags);
            ctx.memory.write::<u8>(pfd + 8, ty);
            ctx.memory.write::<u8>(pfd + 9, color);
            ctx.memory.write::<u8>(pfd + 23, depth);
        };
        let n = wglDescribePixelFormat(ctx, dc, 0, 0, 0);
        assert!(n >= 1);
        assert_eq!(wglDescribePixelFormat(ctx, dc, 1, 39, pfd), 0);
        assert_eq!(wglDescribePixelFormat(ctx, dc, n + 1, 40, pfd), 0);
        assert_eq!(wglDescribePixelFormat(ctx, dc, 0, 40, pfd), 0);
        assert_eq!(wglDescribePixelFormat(ctx, dc, 1, 40, pfd), n);
        assert_eq!(ctx.memory.read::<u16>(pfd), 40);

        let window = PFD_DRAW_TO_WINDOW | PFD_SUPPORT_OPENGL | PFD_DOUBLEBUFFER;
        desc(ctx, window, 0, 24, 32);
        let pf = wglChoosePixelFormat(ctx, dc, pfd);
        assert!(pf > 0);
        assert_eq!(wglDescribePixelFormat(ctx, dc, pf, 40, pfd), n);
        let flags = ctx.memory.read::<u32>(pfd + 4);
        assert_eq!(flags & window, window);
        // PFD_DEPTH_DONTCARE: the least depth any format has (opengl.c:962 expects 0 if one has).
        desc(ctx, window | PFD_DEPTH_DONTCARE, 0, 0, 24);
        let dontcare = wglChoosePixelFormat(ctx, dc, pfd);
        assert!(dontcare > 0);
        wglDescribePixelFormat(ctx, dc, dontcare, 40, pfd);
        assert_eq!(ctx.memory.read::<u8>(pfd + 23), 0);
        // Color index: none (Wine's formats are RGBA too).
        desc(ctx, window, 1, 8, 0);
        assert_eq!(wglChoosePixelFormat(ctx, dc, pfd), 0);

        // Set once.
        assert_eq!(wglGetPixelFormat(ctx, dc), 0);
        assert!(!wglSetPixelFormat(ctx, dc, n + 1, 0));
        assert!(!wglSetPixelFormat(ctx, dc, 0, 0));
        assert!(wglSetPixelFormat(ctx, dc, pf, 0));
        assert!(wglSetPixelFormat(ctx, dc, pf, 0));
        for i in (1..=n).filter(|&i| i != pf) {
            assert!(!wglSetPixelFormat(ctx, dc, i, 0));
        }
        assert_eq!(wglGetPixelFormat(ctx, dc), pf);

        // A handle that isn't a DC.
        let bad = 0xdead;
        let err = || crate::kernel32::last_error();
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(wglGetPixelFormat(ctx, bad), 0);
        assert_eq!(err(), 2000); // ERROR_INVALID_PIXEL_FORMAT
        crate::kernel32::set_last_error(0xdeadbeef);
        assert!(!wglSetPixelFormat(ctx, bad, pf, 0));
        assert_eq!(err(), 6); // ERROR_INVALID_HANDLE
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(wglDescribePixelFormat(ctx, bad, 0, 0, 0), 0);
        assert_eq!(err(), 6);
        crate::kernel32::set_last_error(0xdeadbeef);
        desc(ctx, window, 0, 24, 32);
        assert_eq!(wglChoosePixelFormat(ctx, bad, pfd), 0);
        assert_eq!(err(), 6);
        crate::kernel32::set_last_error(0xdeadbeef);
        assert!(!wglSwapBuffers(ctx, bad));
        assert_eq!(err(), 6);
        crate::kernel32::set_last_error(0xdeadbeef);
        assert_eq!(wglCreateContext(ctx, bad), 0);
        assert_eq!(err(), 6);

        // The host window (HWND 1, made for a window whose class isn't registered, as piglit's)
        // is a window: its DCs take a format, and GetWindowDC shares it (opengl.c:1158).
        let hwnd = crate::user32::create_host_window("pf", 64, 64);
        let wdc = crate::user32::GetDC(ctx, hwnd).to_raw();
        desc(ctx, window, 0, 24, 32);
        let pf = wglChoosePixelFormat(ctx, wdc, pfd);
        assert!(pf > 0);
        assert!(wglSetPixelFormat(ctx, wdc, pf, 0));
        let whole = crate::user32::GetWindowDC(ctx, hwnd).to_raw();
        assert_ne!(whole, 0);
        assert_eq!(wglGetPixelFormat(ctx, whole), pf);
        assert_ne!(wglCreateContext(ctx, whole), 0);
    });
}

/// SDL_GL_CreateContext has no Win32 DC (its window is SDL's): the GL 2.1 context SDL asks for
/// by default is made without the DC and pixel-format checks wglCreateContext applies (issue:
/// d134f516 passed hdc 0 through them and every SDL GL context failed).
#[test]
fn sdl_gl_context_without_a_dc() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::sdl_gl_context_without_a_dc"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            let hglrc = crate::sdl2::SDL_GL_CreateContext(ctx, 0);
            assert_ne!(hglrc, 0);
            assert!(is_context(hglrc));
            // wglCreateContext itself still refuses the NULL DC (opengl.c:1183).
            assert_eq!(wglCreateContext(ctx, 0), 0);
        },
    );
}

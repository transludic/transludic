//! Colour texture images of types other than GL_UNSIGNED_BYTE (GL_FLOAT, GL_UNSIGNED_SHORT,
//! packed types) unpacked as glDrawPixels' (GL 1.1 spec 3.6.3) and stored as 8-bit
//! components (3.8.1; piglit gl-1.0-blend-func uploads GL_RGBA/GL_FLOAT images). Expected
//! values come from the specification's conversions (table 2.6: c / (2^n - 1); floats as
//! given, clamped to [0, 1]), never from this implementation's output. The GL tests run on a
//! real GLES 3 context (EGL surfaceless; skipped without one), each in a process of its own.

use super::front::{GL, Gl};
use super::render::Renderer;
use super::*;

const SCRATCH: u32 = 0x4000;
const GL_FLOAT: u32 = 0x1406;
const GL_UNSIGNED_SHORT: u32 = 0x1403;
const GL_UNSIGNED_SHORT_4_4_4_4: u32 = 0x8033;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_RGBA: u32 = 0x1908;
const GL_RGB: u32 = 0x1907;
const GL_LUMINANCE: u32 = 0x1909;
const GL_ALPHA: u32 = 0x1906;
const GL_LUMINANCE_ALPHA: u32 = 0x190a;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_NEAREST: i32 = 0x2600;
const GL_QUADS: u32 = 7;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_COMPILE: u32 = 0x1300;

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
    let mut ctx = crate::test_util::context_with(0x10_0000);
    glBindTexture(&mut ctx, GL_TEXTURE_2D, 1);
    glTexParameteri(&mut ctx, GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
    glTexParameteri(&mut ctx, GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    Some(ctx)
}

/// A 1x1 texture image of `format`/`ty` from the guest bytes at SCRATCH.
fn tex_image(ctx: &mut Context, format: u32, ty: u32) {
    glTexImage2D(
        ctx,
        GL_TEXTURE_2D,
        0,
        format as i32,
        1,
        1,
        0,
        format,
        ty,
        SCRATCH,
    );
}

/// A quad over the window textured with the bound texture (MODULATE with white: the texel);
/// the pixel at the centre.
fn draw(ctx: &mut Context) -> [u8; 4] {
    glClear(ctx, GL_COLOR_BUFFER_BIT);
    glEnable(ctx, GL_TEXTURE_2D);
    glColor4f(ctx, 1., 1., 1., 1.);
    glBegin(ctx, GL_QUADS);
    for (x, y) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
        glTexCoord2f(ctx, 0.5, 0.5);
        glVertex2f(ctx, x, y);
    }
    glEnd(ctx);
    glDisable(ctx, GL_TEXTURE_2D);
    let mut px = [0u8; 4];
    GL.with_borrow_mut(|g| {
        let g = g.as_mut().unwrap();
        g.flush();
        g.r.read_rect(32, 32, 1, 1, &mut px)
    });
    px
}

/// GL_RGBA/GL_FLOAT (piglit blend-func's images): each float scaled to 8 bits, out of range
/// clamped (3.8.1). Before the fix the upload was refused ("texture format 0x1908/0x1406 not
/// supported") and the quad drew black.
#[test]
fn rgba_float_texture() {
    crate::test_util::in_own_process(concat!(module_path!(), "::rgba_float_texture"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        ctx.memory.write::<[f32; 4]>(SCRATCH, [1.0, 0.0, 2.0, 1.0]);
        tex_image(ctx, GL_RGBA, GL_FLOAT);
        assert_eq!(draw(ctx), [255, 0, 255, 255]);
        ctx.memory.write::<[f32; 4]>(SCRATCH, [0.0, 1.0, -1.0, 1.0]);
        tex_image(ctx, GL_RGBA, GL_FLOAT);
        assert_eq!(draw(ctx), [0, 255, 0, 255]);
    });
}

/// GL_RGB/GL_UNSIGNED_SHORT: 65535 is 1.0, 0 is 0.0 (table 2.6); alpha 1 (3.6.3, RGB to
/// RGBA conversion).
#[test]
fn rgb_unsigned_short_texture() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::rgb_unsigned_short_texture"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            ctx.memory.write::<[u16; 3]>(SCRATCH, [0, 0xffff, 0xffff]);
            tex_image(ctx, GL_RGB, GL_UNSIGNED_SHORT);
            assert_eq!(draw(ctx), [0, 255, 255, 255]);
        },
    );
}

/// GL_LUMINANCE/GL_FLOAT: L in R, G and B, alpha 1 (table 3.15's luminance texel).
#[test]
fn luminance_float_texture() {
    crate::test_util::in_own_process(concat!(module_path!(), "::luminance_float_texture"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        ctx.memory.write::<f32>(SCRATCH, 0.2);
        tex_image(ctx, GL_LUMINANCE, GL_FLOAT);
        assert_eq!(draw(ctx), [51, 51, 51, 255]);
    });
}

/// GL_ALPHA/GL_FLOAT: colour 0 0 0 from the texel, modulated with white: R G B 1 (table
/// 3.18, MODULATE of an ALPHA texture keeps the fragment colour), A from the texel.
#[test]
fn alpha_float_texture() {
    crate::test_util::in_own_process(concat!(module_path!(), "::alpha_float_texture"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        ctx.memory.write::<f32>(SCRATCH, 0.4);
        tex_image(ctx, GL_ALPHA, GL_FLOAT);
        assert_eq!(draw(ctx), [255, 255, 255, 102]);
    });
}

/// GL_LUMINANCE_ALPHA/GL_FLOAT: L in R, G and B, A from the second component.
#[test]
fn luminance_alpha_float_texture() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::luminance_alpha_float_texture"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            ctx.memory.write::<[f32; 2]>(SCRATCH, [0.2, 0.4]);
            tex_image(ctx, GL_LUMINANCE_ALPHA, GL_FLOAT);
            assert_eq!(draw(ctx), [51, 51, 51, 102]);
        },
    );
}

/// GL_RGBA/GL_UNSIGNED_SHORT_4_4_4_4 (GL 1.2 packed): 0xf00f is R 15/15, G 0, B 0, A 15/15.
#[test]
fn rgba_packed_texture() {
    crate::test_util::in_own_process(concat!(module_path!(), "::rgba_packed_texture"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        ctx.memory.write::<u16>(SCRATCH, 0xf00f);
        tex_image(ctx, GL_RGBA, GL_UNSIGNED_SHORT_4_4_4_4);
        assert_eq!(draw(ctx), [255, 0, 0, 255]);
    });
}

/// A compiled GL_FLOAT glTexImage2D keeps its own copy of the pixels (GL 1.1 spec 5.4).
#[test]
fn compiled_float_texture_keeps_pixels() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::compiled_float_texture_keeps_pixels"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            ctx.memory.write::<[f32; 4]>(SCRATCH, [0.0, 0.0, 1.0, 1.0]);
            glNewList(ctx, 1, GL_COMPILE);
            tex_image(ctx, GL_RGBA, GL_FLOAT);
            glEndList(ctx);
            ctx.memory.write::<[f32; 4]>(SCRATCH, [1.0, 0.0, 0.0, 1.0]);
            glCallList(ctx, 1);
            assert_eq!(draw(ctx), [0, 0, 255, 255]);
        },
    );
}

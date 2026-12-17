//! glReadPixels of GL_DEPTH_COMPONENT and GL_STENCIL_INDEX on the GL 1.x front (render/zs.rs,
//! front.rs read_depth_stencil), on a real GLES 3 context (EGL surfaceless; the GL tests are
//! skipped without one). Expected values come from the GL 1.1 spec 4.3.2 and Mesa's packing
//! (main/pack.c _mesa_pack_depth_span and _mesa_pack_stencil_span with main/macros.h's
//! conversions, main/readpix.c read_uint_depth_pixels for a Z24 buffer read as
//! GL_UNSIGNED_INT, main/pixeltransfer.c for the transfer operations), computed by hand at
//! each check; never from this implementation's output. Each GL test runs in a process of
//! its own.

use super::front::{GL, Gl};
use super::pack::{self, Clip, e};
use super::render::Renderer;
use super::*;

const SCRATCH: u32 = 0x4000;
const GL_DEPTH_COMPONENT: u32 = 0x1902;
const GL_STENCIL_INDEX: u32 = 0x1901;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_DEPTH_BUFFER_BIT: u32 = 0x0100;
const GL_STENCIL_BUFFER_BIT: u32 = 0x0400;
const GL_PACK_ALIGNMENT: u32 = 0x0d05;
const GL_MAP_STENCIL: u32 = 0x0d11;
const GL_INDEX_SHIFT: u32 = 0x0d12;
const GL_INDEX_OFFSET: u32 = 0x0d13;
const GL_DEPTH_SCALE: u32 = 0x0d1e;
const GL_DEPTH_BIAS: u32 = 0x0d1f;
const GL_PIXEL_MAP_S_TO_S: u32 = 0x0c71;
const GL_SCISSOR_TEST: u32 = 0x0c11;

/// macros.h at d = 0.5 and 1: FLOAT_TO_UBYTE (GLubyte)(GLint)(d * 255) = 127, 255;
/// FLOAT_TO_BYTE (((GLint)(255 d)) - 1) / 2 = 63, 127; CLAMPED_FLOAT_TO_USHORT
/// lroundeven(d * 65535) = 32768 (32767.5 to even), 65535; FLOAT_TO_SHORT
/// (((GLint)(65535 d)) - 1) / 2 = 16383, 32767; FLOAT_TO_UINT (GLuint)(d * 4294967295.0) =
/// 2147483647, 4294967295; FLOAT_TO_INT (GLint)(2147483647.0 * d) = 1073741823, 2147483647.
/// At 0, FLOAT_TO_BYTE is (0 - 1) / 2 = 0 (C division truncates).
#[test]
fn depth_conversions_are_mesas() {
    assert_eq!(pack::depth_bytes(e::UNSIGNED_BYTE, 0.5), [127]);
    assert_eq!(pack::depth_bytes(e::UNSIGNED_BYTE, 1.), [255]);
    assert_eq!(pack::depth_bytes(e::BYTE, 0.5), [63]);
    assert_eq!(pack::depth_bytes(e::BYTE, 1.), [127]);
    assert_eq!(pack::depth_bytes(e::BYTE, 0.), [0]);
    assert_eq!(
        pack::depth_bytes(e::UNSIGNED_SHORT, 0.5),
        32768u16.to_le_bytes()
    );
    assert_eq!(
        pack::depth_bytes(e::UNSIGNED_SHORT, 1.),
        65535u16.to_le_bytes()
    );
    assert_eq!(pack::depth_bytes(e::SHORT, 0.5), 16383i16.to_le_bytes());
    assert_eq!(pack::depth_bytes(e::SHORT, 1.), 32767i16.to_le_bytes());
    assert_eq!(
        pack::depth_bytes(e::UNSIGNED_INT, 0.5),
        2147483647u32.to_le_bytes()
    );
    assert_eq!(
        pack::depth_bytes(e::UNSIGNED_INT, 1.),
        u32::MAX.to_le_bytes()
    );
    assert_eq!(pack::depth_bytes(e::INT, 0.5), 1073741823i32.to_le_bytes());
    assert_eq!(pack::depth_bytes(e::INT, 1.), i32::MAX.to_le_bytes());
    assert_eq!(pack::depth_bytes(e::FLOAT, 0.25), 0.25f32.to_le_bytes());
}

/// _mesa_pack_stencil_span: the index itself, GL_BYTE only its low 7 bits, GL_FLOAT a float.
#[test]
fn stencil_conversions_are_mesas() {
    assert_eq!(pack::stencil_bytes(e::UNSIGNED_BYTE, 0xa5), [0xa5]);
    assert_eq!(pack::stencil_bytes(e::BYTE, 0xa5), [0x25]);
    assert_eq!(pack::stencil_bytes(e::SHORT, 0xa5), 0xa5u16.to_le_bytes());
    assert_eq!(
        pack::stencil_bytes(e::UNSIGNED_INT, 0xa5),
        0xa5u32.to_le_bytes()
    );
    assert_eq!(pack::stencil_bytes(e::FLOAT, 7), 7f32.to_le_bytes());
}

/// GL 1.1 spec 3.6.4 (as 4.3.2 packs): a row of 3 one-byte indices is padded to 4 at
/// alignment 4; 2-byte values at alignment 2 aren't padded; the clipped part goes at its
/// offset in the program's rectangle.
#[test]
fn single_component_rows_padded() {
    let c = Clip {
        x: 0,
        y: 0,
        w: 3,
        h: 2,
        dx: 0,
        dy: 0,
    };
    let rows = pack::place_single(&[1, 2, 3, 4, 5, 6], c, 3, e::UNSIGNED_BYTE, 4).unwrap();
    assert_eq!(rows, [(0, vec![1, 2, 3]), (4, vec![4, 5, 6])]);
    let c = Clip {
        x: 0,
        y: 0,
        w: 1,
        h: 2,
        dx: 1,
        dy: 1,
    };
    let rows = pack::place_single(&[1, 0, 2, 0], c, 3, e::UNSIGNED_SHORT, 2).unwrap();
    // Stride 3 * 2 = 6 bytes; row dy=1 at 6, pixel dx=1 at +2.
    assert_eq!(rows, [(8, vec![1, 0]), (14, vec![2, 0])]);
}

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
    Some(crate::test_util::context_with(0x10_0000))
}

fn pixel(x: i32, y: i32) -> [u8; 4] {
    let mut px = [0u8; 4];
    GL.with_borrow_mut(|g| {
        if let Some(g) = g.as_mut() {
            g.flush();
            g.r.read_rect(x, y, 1, 1, &mut px)
        }
    });
    px
}

/// A depth buffer cleared to k / (2^24 - 1) holds k (GLES 3.0 2.13.1 converts to fixed point
/// rounding to nearest). Read as GL_UNSIGNED_INT with no scale or bias, Mesa's
/// read_uint_depth_pixels gives the 24 bits replicated into 32: (k << 8) | (k >> 16). Two
/// values one step apart near 1 stay apart (piglit gl-1.4-polygon-offset compares such).
#[test]
fn depth_as_unsigned_int() {
    crate::test_util::in_own_process(concat!(module_path!(), "::depth_as_unsigned_int"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        for k in [0u32, 0x00ffff, 0x123456, 0xfffffd, 0xfffffe, 0xffffff] {
            glClearDepth(ctx, f64::from(k) / 16777215.);
            glClear(ctx, GL_DEPTH_BUFFER_BIT);
            ctx.memory.write::<u32>(SCRATCH, 0xdead_beef);
            glReadPixels(
                ctx,
                5,
                7,
                1,
                1,
                GL_DEPTH_COMPONENT,
                e::UNSIGNED_INT,
                SCRATCH,
            );
            assert_eq!(glGetError(ctx), 0);
            assert_eq!(
                ctx.memory.read::<u32>(SCRATCH),
                (k << 8) | (k >> 16),
                "k={k:#x}"
            );
        }
    });
}

/// As GL_FLOAT: k / (2^24 - 1) (Mesa: _mesa_unpack_float_z_row of a 24-bit unorm); with
/// GL_DEPTH_SCALE 0.5 and GL_DEPTH_BIAS 0.25, d * 0.5 + 0.25 (_mesa_scale_and_bias_depth),
/// which also takes GL_UNSIGNED_INT off the replicating path: FLOAT_TO_UINT of 0.75.
#[test]
fn depth_as_float_with_scale_and_bias() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::depth_as_float_with_scale_and_bias"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            glClearDepth(ctx, 0.25);
            glClear(ctx, GL_DEPTH_BUFFER_BIT);
            glReadPixels(ctx, 0, 0, 1, 1, GL_DEPTH_COMPONENT, e::FLOAT, SCRATCH);
            // 0.25 * (2^24 - 1) = 4194303.75 rounds to 4194304.
            let want = (4194304f64 * (1.0 / 16777215.0)) as f32;
            assert_eq!(ctx.memory.read::<f32>(SCRATCH), want);
            glClearDepth(ctx, 1.);
            glClear(ctx, GL_DEPTH_BUFFER_BIT);
            glPixelTransferf(ctx, GL_DEPTH_SCALE, 0.5);
            glPixelTransferf(ctx, GL_DEPTH_BIAS, 0.25);
            glReadPixels(ctx, 0, 0, 1, 1, GL_DEPTH_COMPONENT, e::FLOAT, SCRATCH);
            assert_eq!(ctx.memory.read::<f32>(SCRATCH), 0.75);
            glReadPixels(
                ctx,
                0,
                0,
                1,
                1,
                GL_DEPTH_COMPONENT,
                e::UNSIGNED_INT,
                SCRATCH,
            );
            assert_eq!(
                ctx.memory.read::<u32>(SCRATCH),
                (0.75f64 * 4294967295.0) as u32
            );
            assert_eq!(glGetError(ctx), 0);
        },
    );
}

/// Mesa's _mesa_unpack_float_z_row turns a 24-bit unorm into float in double (z * (1.0 /
/// 0xffffff), cast once). k = 0xc0c0bf: in double that is 0.75294111..., which
/// FLOAT_TO_UBYTE takes to 191; a product formed in f32 lands one ulp higher and gives 192.
#[test]
fn depth_z24_to_float_in_double() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::depth_z24_to_float_in_double"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            let k = 12632255u32;
            glClearDepth(ctx, f64::from(k) / 16777215.);
            glClear(ctx, GL_DEPTH_BUFFER_BIT);
            glReadPixels(
                ctx,
                0,
                0,
                1,
                1,
                GL_DEPTH_COMPONENT,
                e::UNSIGNED_BYTE,
                SCRATCH,
            );
            assert_eq!(ctx.memory.read::<u8>(SCRATCH), 191);
            glReadPixels(ctx, 0, 0, 1, 1, GL_DEPTH_COMPONENT, e::FLOAT, SCRATCH);
            let want = (f64::from(k) * (1.0 / 16777215.0)) as f32;
            assert_eq!(ctx.memory.read::<f32>(SCRATCH), want);
            assert_eq!(glGetError(ctx), 0);
        },
    );
}

/// The stencil as cleared (glClearStencil 0xa5) in every type; through GL_INDEX_OFFSET 1
/// (0xa6), GL_INDEX_SHIFT 1 (0xa5 << 1 kept to 8 bits: 0x4a) and GL_MAP_STENCIL with a
/// 2-entry S_TO_S map ([3, 9]: 0xa5 & 1 = 1 picks 9). Mesa:
/// _mesa_apply_stencil_transfer_ops.
#[test]
fn stencil_with_transfer() {
    crate::test_util::in_own_process(concat!(module_path!(), "::stencil_with_transfer"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        glClearStencil(ctx, 0xa5);
        glClear(ctx, GL_STENCIL_BUFFER_BIT);
        let read = |ctx: &mut Context, ty: u32| {
            ctx.memory.write::<u32>(SCRATCH, 0xdead_beef);
            glReadPixels(ctx, 10, 10, 1, 1, GL_STENCIL_INDEX, ty, SCRATCH);
            ctx.memory.read::<u32>(SCRATCH)
        };
        assert_eq!(read(ctx, e::UNSIGNED_INT), 0xa5);
        assert_eq!(read(ctx, e::UNSIGNED_BYTE), 0xdead_bea5);
        assert_eq!(read(ctx, e::BYTE), 0xdead_be25);
        assert_eq!(read(ctx, e::UNSIGNED_SHORT), 0xdead_00a5);
        assert_eq!(f32::from_bits(read(ctx, e::FLOAT)), 165.);
        glPixelTransferf(ctx, GL_INDEX_OFFSET, 1.);
        assert_eq!(read(ctx, e::UNSIGNED_INT), 0xa6);
        glPixelTransferf(ctx, GL_INDEX_OFFSET, 0.);
        glPixelTransferf(ctx, GL_INDEX_SHIFT, 1.);
        assert_eq!(read(ctx, e::UNSIGNED_INT), 0x4a);
        glPixelTransferf(ctx, GL_INDEX_SHIFT, 0.);
        ctx.memory.write::<f32>(SCRATCH + 64, 3.);
        ctx.memory.write::<f32>(SCRATCH + 68, 9.);
        glPixelMapfv(ctx, GL_PIXEL_MAP_S_TO_S, 2, SCRATCH + 64);
        glPixelTransferf(ctx, GL_MAP_STENCIL, 1.);
        assert_eq!(read(ctx, e::UNSIGNED_INT), 9);
        assert_eq!(glGetError(ctx), 0);
    });
}

/// Every stencil bit comes back, per pixel: a scissored clear to 0x5a over a clear to 0xff
/// leaves both, side by side (the scissor box limits glClear, GL 1.1 spec 4.2.3); a 3-pixel
/// GL_UNSIGNED_BYTE row is padded to 4 at GL_PACK_ALIGNMENT 4, the padding left alone.
#[test]
fn stencil_rows_and_bits() {
    crate::test_util::in_own_process(concat!(module_path!(), "::stencil_rows_and_bits"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        glClearStencil(ctx, 0xff);
        glClear(ctx, GL_STENCIL_BUFFER_BIT);
        glEnable(ctx, GL_SCISSOR_TEST);
        glScissor(ctx, 0, 0, 2, 64);
        glClearStencil(ctx, 0x5a);
        glClear(ctx, GL_STENCIL_BUFFER_BIT);
        glDisable(ctx, GL_SCISSOR_TEST);
        for i in 0..8 {
            ctx.memory.write::<u8>(SCRATCH + i, 0xee);
        }
        glPixelStorei(ctx, GL_PACK_ALIGNMENT, 4);
        glReadPixels(ctx, 0, 0, 3, 2, GL_STENCIL_INDEX, e::UNSIGNED_BYTE, SCRATCH);
        assert_eq!(glGetError(ctx), 0);
        assert_eq!(
            ctx.memory.read::<[u8; 4]>(SCRATCH),
            [0x5a, 0x5a, 0xff, 0xee]
        );
        assert_eq!(
            ctx.memory.read::<[u8; 4]>(SCRATCH + 4),
            [0x5a, 0x5a, 0xff, 0xee]
        );
    });
}

/// The readback's passes leave the program's state as it was: the colour write mask (green
/// off), the clear colour and the scissor test still apply to the next glClear (only the
/// scissor box, x < 4, is cleared, without green). Depth and stencil are read whatever
/// glReadBuffer selects (Mesa: main/framebuffer.c renderbuffer_exists).
#[test]
fn state_kept_across_a_read() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::state_kept_across_a_read"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            glClearColor(ctx, 0., 0., 0., 0.);
            glClear(ctx, GL_COLOR_BUFFER_BIT);
            glClearColor(ctx, 1., 1., 1., 1.);
            glColorMask(ctx, 1, 0, 1, 1);
            glEnable(ctx, GL_SCISSOR_TEST);
            glScissor(ctx, 0, 0, 4, 64);
            glReadBuffer(ctx, 0); // GL_NONE: colour reads are refused, depth isn't
            glReadPixels(ctx, 0, 0, 2, 2, GL_DEPTH_COMPONENT, e::FLOAT, SCRATCH);
            assert_eq!(glGetError(ctx), 0);
            glReadBuffer(ctx, 0x0405); // GL_BACK
            glClear(ctx, GL_COLOR_BUFFER_BIT);
            assert_eq!(pixel(1, 1), [255, 0, 255, 255]);
            assert_eq!(pixel(10, 1), [0, 0, 0, 0]);
        },
    );
}

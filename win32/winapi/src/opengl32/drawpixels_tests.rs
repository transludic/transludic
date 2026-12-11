//! glDrawPixels on the GL 1.x front (issue 0157): unpacking (unpack.rs) and drawing at the
//! raster position, on a real GLES 3 context (EGL surfaceless; the drawing tests are skipped
//! without one). Expected values come from the GL specifications, cited at each check: GL
//! 1.2.1 spec 3.6.4 and tables 3.5-3.11 (formats, types, packed layouts, the component
//! conversions), 2.12 (the raster position) and Mesa main/drawpix.c / main/glformats.c for the
//! error order; never from this implementation's output. Each drawing test runs in a process
//! of its own.

use super::front::{GL, Gl};
use super::render::Renderer;
use super::unpack::{self, Store};
use super::*;

const SCRATCH: u32 = 0x4000;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_RGB: u32 = 0x1907;
const GL_RGBA: u32 = 0x1908;
const GL_BGR: u32 = 0x80e0;
const GL_BGRA: u32 = 0x80e1;
const GL_LUMINANCE: u32 = 0x1909;
const GL_LUMINANCE_ALPHA: u32 = 0x190a;
const GL_ALPHA: u32 = 0x1906;
const GL_BYTE: u32 = 0x1400;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_UNSIGNED_SHORT: u32 = 0x1403;
const GL_FLOAT: u32 = 0x1406;
const GL_BITMAP: u32 = 0x1a00;
const GL_INVALID_ENUM: u32 = 0x0500;
const GL_INVALID_VALUE: u32 = 0x0501;
const GL_INVALID_OPERATION: u32 = 0x0502;
const GL_COMPILE: u32 = 0x1300;
const GL_UNPACK_SWAP_BYTES: u32 = 0x0cf0;
const GL_UNPACK_ROW_LENGTH: u32 = 0x0cf2;
const GL_UNPACK_SKIP_PIXELS: u32 = 0x0cf4;
const GL_UNPACK_ALIGNMENT: u32 = 0x0cf5;
const GL_ZOOM_X: u32 = 0x0d16;

fn rgba(data: &[u8], w: u32, h: u32, format: u32, ty: u32, align: u32, s: Store) -> Vec<u8> {
    unpack::unpack(data, w, h, format, ty, align, &s).expect("supported pair")
}

/// Table 3.6: unsigned c / (2^n - 1); a missing A is 1 and missing colour 0; luminance is
/// R = G = B (3.6.4 "Conversion to RGB"); BGR(A) swaps red and blue (GL 1.2 3.6.4).
#[test]
fn plain_formats() {
    let s = Store::default();
    assert_eq!(
        rgba(&[10, 20, 30], 1, 1, GL_RGB, GL_UNSIGNED_BYTE, 1, s),
        [10, 20, 30, 255]
    );
    assert_eq!(
        rgba(&[10, 20, 30], 1, 1, GL_BGR, GL_UNSIGNED_BYTE, 1, s),
        [30, 20, 10, 255]
    );
    assert_eq!(
        rgba(&[10, 20, 30, 40], 1, 1, GL_BGRA, GL_UNSIGNED_BYTE, 1, s),
        [30, 20, 10, 40]
    );
    assert_eq!(
        rgba(&[77], 1, 1, GL_LUMINANCE, GL_UNSIGNED_BYTE, 1, s),
        [77, 77, 77, 255]
    );
    assert_eq!(
        rgba(&[77, 9], 1, 1, GL_LUMINANCE_ALPHA, GL_UNSIGNED_BYTE, 1, s),
        [77, 77, 77, 9]
    );
    assert_eq!(
        rgba(&[9], 1, 1, GL_ALPHA, GL_UNSIGNED_BYTE, 1, s),
        [0, 0, 0, 9]
    );
    // Signed: 127 is 1.0; a negative value clamps to 0 in the colour buffer (3.6.4).
    assert_eq!(
        rgba(&[127, 0x80, 0, 127], 1, 1, GL_RGBA, GL_BYTE, 1, s),
        [255, 0, 0, 255]
    );
    // Floats as given, clamped to [0, 1]: 0.5 -> 127.5 rounds to 128 (2.13.9's conversion).
    let f: Vec<u8> = [0.5f32, 0.2, 0.8, 2.0]
        .iter()
        .flat_map(|v| v.to_le_bytes())
        .collect();
    assert_eq!(rgba(&f, 1, 1, GL_RGBA, GL_FLOAT, 4, s), [128, 51, 204, 255]);
    // 16-bit: 0xffff is 1.0.
    assert_eq!(
        rgba(
            &[0xff, 0xff, 0, 0, 0, 0x80],
            1,
            1,
            GL_RGB,
            GL_UNSIGNED_SHORT,
            2,
            s
        ),
        [255, 0, 128, 255]
    );
}

/// Tables 3.8-3.11: the first component in the most significant bits, or in the least for
/// the _REV types; each field is c / (2^bits - 1).
#[test]
fn packed_types() {
    let s = Store::default();
    let px = |v: u32, size: usize, format: u32, ty: u32| {
        rgba(&v.to_le_bytes()[..size], 1, 1, format, ty, 1, s)
    };
    assert_eq!(
        px(0xf800, 2, GL_RGB, unpack::UNSIGNED_SHORT_5_6_5),
        [255, 0, 0, 255]
    );
    assert_eq!(
        px(0x001f, 2, GL_RGB, unpack::UNSIGNED_SHORT_5_6_5_REV),
        [255, 0, 0, 255]
    );
    assert_eq!(
        px(0x07e0, 2, GL_RGB, unpack::UNSIGNED_SHORT_5_6_5),
        [0, 255, 0, 255]
    );
    assert_eq!(
        px(0xe0, 1, GL_RGB, unpack::UNSIGNED_BYTE_3_3_2),
        [255, 0, 0, 255]
    );
    assert_eq!(
        px(0x07, 1, GL_RGB, unpack::UNSIGNED_BYTE_2_3_3_REV),
        [255, 0, 0, 255]
    );
    assert_eq!(
        px(0xc0, 1, GL_RGB, unpack::UNSIGNED_BYTE_2_3_3_REV),
        [0, 0, 255, 255]
    );
    assert_eq!(
        px(0x000f, 2, GL_RGBA, unpack::UNSIGNED_SHORT_4_4_4_4),
        [0, 0, 0, 255]
    );
    assert_eq!(
        px(0xf000, 2, GL_RGBA, unpack::UNSIGNED_SHORT_4_4_4_4),
        [255, 0, 0, 0]
    );
    assert_eq!(
        px(0x0001, 2, GL_RGBA, unpack::UNSIGNED_SHORT_5_5_5_1),
        [0, 0, 0, 255]
    );
    assert_eq!(
        px(0x8000, 2, GL_RGBA, unpack::UNSIGNED_SHORT_1_5_5_5_REV),
        [0, 0, 0, 255]
    );
    assert_eq!(
        px(0x11223344, 4, GL_RGBA, unpack::UNSIGNED_INT_8_8_8_8),
        [0x11, 0x22, 0x33, 0x44]
    );
    assert_eq!(
        px(0x11223344, 4, GL_RGBA, unpack::UNSIGNED_INT_8_8_8_8_REV),
        [0x44, 0x33, 0x22, 0x11]
    );
    // BGRA with 8_8_8_8_REV: the bytes in memory are B, G, R, A.
    assert_eq!(
        px(0x80ff0000, 4, GL_BGRA, unpack::UNSIGNED_INT_8_8_8_8_REV),
        [255, 0, 0, 128]
    );
    assert_eq!(
        px(0xffc00000, 4, GL_RGBA, unpack::UNSIGNED_INT_10_10_10_2),
        [255, 0, 0, 0]
    );
    assert_eq!(
        px(0xc0000000, 4, GL_RGBA, unpack::UNSIGNED_INT_2_10_10_10_REV),
        [0, 0, 0, 255]
    );
}

/// Table 3.1 and 3.6.4: rows padded to the alignment, GL_UNPACK_ROW_LENGTH rows, skipped
/// pixels, and byte swapping of each element.
#[test]
fn unpack_state() {
    let s = Store::default();
    // 1x2 RGB bytes at alignment 4: each row is padded to 4 bytes.
    let data = [1, 2, 3, 0, 4, 5, 6, 0];
    assert_eq!(
        rgba(&data, 1, 2, GL_RGB, GL_UNSIGNED_BYTE, 4, s),
        [1, 2, 3, 255, 4, 5, 6, 255]
    );
    assert_eq!(
        unpack::layout(1, 2, GL_RGB, GL_UNSIGNED_BYTE, 4, &s),
        Some((0, 4, 7))
    );
    // Row length 2, one skipped pixel: the second pixel of each 2-pixel row.
    let s2 = Store {
        row_length: 2,
        skip_pixels: 1,
        ..s
    };
    let data = [0, 0, 0, 9, 9, 9, 0, 0, 0, 0, 0, 0, 8, 8, 8];
    assert_eq!(
        rgba(&data, 1, 2, GL_RGB, GL_UNSIGNED_BYTE, 1, s2)[..],
        [9, 9, 9, 255, 0, 0, 0, 255]
    );
    // Swapped 16-bit elements: bytes 0x00 0xff are 0xff00 (65280 / 65535 -> 254) little-endian,
    // 0x00ff (255 / 65535 -> 1) swapped.
    let sw = Store {
        swap_bytes: true,
        ..s
    };
    assert_eq!(
        rgba(&[0x00, 0xff], 1, 1, GL_ALPHA, GL_UNSIGNED_SHORT, 2, s),
        [0, 0, 0, 254]
    );
    assert_eq!(
        rgba(&[0x00, 0xff], 1, 1, GL_ALPHA, GL_UNSIGNED_SHORT, 2, sw),
        [0, 0, 0, 1]
    );
}

/// Mesa main/glformats.c _mesa_error_check_format_and_type: a packed type with a format of
/// another component count is GL_INVALID_OPERATION (piglit general/draw-pixels.c checks it),
/// an unknown name GL_INVALID_ENUM, GL_BITMAP with a colour format GL_INVALID_ENUM.
#[test]
fn format_type_errors() {
    assert_eq!(unpack::check(GL_RGBA, GL_UNSIGNED_BYTE), None);
    assert_eq!(unpack::check(GL_RGB, unpack::UNSIGNED_SHORT_5_6_5), None);
    assert_eq!(
        unpack::check(GL_BGRA, unpack::UNSIGNED_INT_8_8_8_8_REV),
        None
    );
    let op = Some(GL_INVALID_OPERATION);
    assert_eq!(unpack::check(GL_BGR, unpack::UNSIGNED_SHORT_5_6_5), op);
    assert_eq!(unpack::check(GL_RGBA, unpack::UNSIGNED_BYTE_3_3_2), op);
    assert_eq!(unpack::check(GL_RGB, unpack::UNSIGNED_SHORT_4_4_4_4), op);
    assert_eq!(
        unpack::check(GL_LUMINANCE, unpack::UNSIGNED_INT_10_10_10_2),
        op
    );
    assert_eq!(
        unpack::check(0x1234, GL_UNSIGNED_BYTE),
        Some(GL_INVALID_ENUM)
    );
    assert_eq!(unpack::check(GL_RGBA, 0x1234), Some(GL_INVALID_ENUM));
    assert_eq!(unpack::check(GL_RGBA, GL_BITMAP), Some(GL_INVALID_ENUM));
}

/// The test's GL front on a 64x64 window, or None without EGL.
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
        let g = g.as_mut().unwrap();
        g.flush();
        g.r.read_rect(x, y, 1, 1, &mut px)
    });
    px
}

/// `n` RGBA float pixels of `c` at SCRATCH (piglit texturing/copyteximage.c draws this way).
fn floats(ctx: &mut Context, n: u32, c: [f32; 4]) {
    for i in 0..n * 4 {
        let v = c.get((i % 4) as usize).copied().unwrap_or(0.);
        ctx.memory.write::<f32>(SCRATCH + 4 * i, v);
    }
}

fn clear(ctx: &mut Context) {
    glClearColor(ctx, 0., 0., 0., 0.);
    glClear(ctx, GL_COLOR_BUFFER_BIT);
}

/// glRasterPos2f(0, 0) with identity matrices is the window's center (2.12, 2.10.1: (32, 32)
/// in a 64x64 viewport); a 4x4 GL_RGBA/GL_FLOAT rectangle covers [32, 36) in x and y, in the
/// given colour converted as table 3.6 (0.5, 0.2, 0.8, 0.4 -> 128, 51, 204, 102), and nothing
/// else. Before the fix nothing was drawn.
#[test]
fn draws_at_raster_position() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::draws_at_raster_position"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            clear(ctx);
            floats(ctx, 16, [0.5, 0.2, 0.8, 0.4]);
            glRasterPos2f(ctx, 0., 0.);
            glDrawPixels(ctx, 4, 4, GL_RGBA, GL_FLOAT, SCRATCH);
            assert_eq!(glGetError(ctx), 0);
            assert_eq!(pixel(32, 32), [128, 51, 204, 102]);
            assert_eq!(pixel(35, 35), [128, 51, 204, 102]);
            assert_eq!(pixel(31, 32), [0, 0, 0, 0]);
            assert_eq!(pixel(36, 35), [0, 0, 0, 0]);
            assert_eq!(pixel(35, 36), [0, 0, 0, 0]);
            // The rows go upward from the raster position (3.6.4): the first row is the bottom.
            for i in 0..4 {
                ctx.memory
                    .write::<[u8; 4]>(SCRATCH + 4 * i, [255, 0, 0, 255]);
            }
            for i in 4..8 {
                ctx.memory
                    .write::<[u8; 4]>(SCRATCH + 4 * i, [0, 255, 0, 255]);
            }
            glRasterPos2f(ctx, -1., -1.);
            glDrawPixels(ctx, 4, 2, GL_RGBA, GL_UNSIGNED_BYTE, SCRATCH);
            assert_eq!(pixel(0, 0), [255, 0, 0, 255]);
            assert_eq!(pixel(3, 1), [0, 255, 0, 255]);
            assert_eq!(pixel(0, 2), [0, 0, 0, 0]);
        },
    );
}

/// GL 1.1 spec 2.12: a raster position outside the clip volume is invalid and glDrawPixels
/// then draws nothing, without an error (Mesa drawpix.c: "no-op, not an error"). Errors in
/// Mesa's order: a negative size GL_INVALID_VALUE, a packed type the format can't take
/// GL_INVALID_OPERATION; a zero size draws nothing.
#[test]
fn invalid_raster_position_and_errors() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::invalid_raster_position_and_errors"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            clear(ctx);
            floats(ctx, 1, [1., 1., 1., 1.]);
            glRasterPos2f(ctx, 2., 0.);
            glDrawPixels(ctx, 1, 1, GL_RGBA, GL_FLOAT, SCRATCH);
            assert_eq!(glGetError(ctx), 0);
            for x in [0, 32, 63] {
                assert_eq!(pixel(x, 32), [0, 0, 0, 0]);
            }
            glRasterPos2f(ctx, 0., 0.);
            glDrawPixels(ctx, -1, 1, GL_RGBA, GL_FLOAT, SCRATCH);
            assert_eq!(glGetError(ctx), GL_INVALID_VALUE);
            glDrawPixels(ctx, 1, 1, GL_RGBA, unpack::UNSIGNED_SHORT_5_6_5, SCRATCH);
            assert_eq!(glGetError(ctx), GL_INVALID_OPERATION);
            glDrawPixels(ctx, 0, 1, GL_RGBA, GL_FLOAT, SCRATCH);
            assert_eq!(glGetError(ctx), 0);
            assert_eq!(pixel(32, 32), [0, 0, 0, 0]);
        },
    );
}

/// glPixelZoom(2, 2) (3.6.4): each pixel covers a 2x2 square; glGet returns the factors.
/// glPixelStorei's row length and skipped pixels pick the rectangle out of a wider image.
#[test]
fn zoom_and_unpack_state() {
    crate::test_util::in_own_process(concat!(module_path!(), "::zoom_and_unpack_state"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        clear(ctx);
        // A 3-pixel-wide image; the rectangle is its middle column, 1x2.
        let red = [255u8, 0, 0, 255];
        let blue = [0u8, 0, 255, 255];
        let black = [0u8, 0, 0, 255];
        for (i, p) in [black, red, black, black, blue, black].iter().enumerate() {
            ctx.memory.write::<[u8; 4]>(SCRATCH + 4 * i as u32, *p);
        }
        glPixelStorei(ctx, GL_UNPACK_ROW_LENGTH, 3);
        glPixelStorei(ctx, GL_UNPACK_SKIP_PIXELS, 1);
        glPixelZoom(ctx, 2., 2.);
        glGetFloatv(ctx, GL_ZOOM_X, SCRATCH + 0x100);
        assert_eq!(ctx.memory.read::<f32>(SCRATCH + 0x100), 2.);
        glRasterPos2f(ctx, 0., 0.);
        glDrawPixels(ctx, 1, 2, GL_RGBA, GL_UNSIGNED_BYTE, SCRATCH);
        assert_eq!(glGetError(ctx), 0);
        assert_eq!(pixel(32, 32), red);
        assert_eq!(pixel(33, 33), red);
        assert_eq!(pixel(33, 34), blue);
        assert_eq!(pixel(32, 35), blue);
        assert_eq!(pixel(34, 32), [0, 0, 0, 0]);
        assert_eq!(pixel(32, 36), [0, 0, 0, 0]);
        // Back to the initial state; a swapped 16-bit luminance (0x00ff becomes 0xff00,
        // 65280 / 65535 -> 254).
        glPixelZoom(ctx, 1., 1.);
        glPixelStorei(ctx, GL_UNPACK_ROW_LENGTH, 0);
        glPixelStorei(ctx, GL_UNPACK_SKIP_PIXELS, 0);
        glPixelStorei(ctx, GL_UNPACK_SWAP_BYTES, 1);
        glPixelStorei(ctx, GL_UNPACK_ALIGNMENT, 2);
        ctx.memory.write::<u16>(SCRATCH, 0x00ff);
        clear(ctx);
        glRasterPos2f(ctx, 0., 0.);
        glDrawPixels(ctx, 1, 1, GL_LUMINANCE, GL_UNSIGNED_SHORT, SCRATCH);
        assert_eq!(pixel(32, 32), [254, 254, 254, 255]);
    });
}

/// GL 1.1 spec 5.4: a display list holds the pixels as they were when it was compiled; the
/// program's memory may change afterwards.
#[test]
fn list_copies_pixels() {
    crate::test_util::in_own_process(concat!(module_path!(), "::list_copies_pixels"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        clear(ctx);
        ctx.memory.write::<[u8; 4]>(SCRATCH, [0, 255, 0, 255]);
        glNewList(ctx, 1, GL_COMPILE);
        glRasterPos2f(ctx, 0., 0.);
        glDrawPixels(ctx, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, SCRATCH);
        glEndList(ctx);
        // GL_COMPILE: nothing drawn yet.
        assert_eq!(pixel(32, 32), [0, 0, 0, 0]);
        ctx.memory.write::<[u8; 4]>(SCRATCH, [255, 0, 0, 255]);
        glCallList(ctx, 1);
        assert_eq!(pixel(32, 32), [0, 255, 0, 255]);
    });
}

/// Desktop GL takes GL_HALF_FLOAT with every colour format (Mesa main/glformats.c
/// _mesa_error_check_format_and_type; the narrower list is GL_HALF_FLOAT_OES on GLES).
/// Review round 1 (b): GREEN, BLUE, BGR and BGRA were refused.
#[test]
fn half_float_takes_every_colour_format() {
    const GL_GREEN: u32 = 0x1904;
    const GL_BLUE: u32 = 0x1905;
    for f in [GL_GREEN, GL_BLUE, GL_BGR, GL_BGRA, GL_RGBA, GL_RGB] {
        assert_eq!(unpack::check(f, unpack::HALF_FLOAT), None, "{f:#x}");
    }
}

/// GL 1.1 spec 3.6.4: pixel rectangles are not polygons, so face culling and polygon offset
/// don't apply (Mesa state_tracker/st_cb_drawpixels.c draws with its own rasterizer state).
/// Review round 1 (a): with glCullFace(GL_FRONT_AND_BACK) nothing was drawn.
#[test]
fn not_culled() {
    crate::test_util::in_own_process(concat!(module_path!(), "::not_culled"), || {
        const GL_CULL_FACE: u32 = 0x0b44;
        const GL_POLYGON_OFFSET_FILL: u32 = 0x8037;
        const GL_FRONT_AND_BACK: u32 = 0x0408;
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        clear(ctx);
        glEnable(ctx, GL_CULL_FACE);
        glCullFace(ctx, GL_FRONT_AND_BACK);
        glEnable(ctx, GL_POLYGON_OFFSET_FILL);
        ctx.memory.write::<[u8; 4]>(SCRATCH, [0, 255, 0, 255]);
        glRasterPos2f(ctx, 0., 0.);
        glDrawPixels(ctx, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, SCRATCH);
        assert_eq!(glGetError(ctx), 0);
        assert_eq!(pixel(32, 32), [0, 255, 0, 255]);
        // The program's culling is still on afterwards (glIsEnabled from the front's state).
        assert_eq!(glIsEnabled(ctx, GL_CULL_FACE), 1);
    });
}

/// GL 1.1 table 6.20: the unpack state reads back with glGetIntegerv (review round 1 (c):
/// swap bytes, row length and the skips read 0).
#[test]
fn unpack_state_queries() {
    crate::test_util::in_own_process(concat!(module_path!(), "::unpack_state_queries"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        const GL_UNPACK_SKIP_ROWS: u32 = 0x0cf3;
        let out = SCRATCH + 0x100;
        for (p, v) in [
            (GL_UNPACK_SWAP_BYTES, 1),
            (GL_UNPACK_ROW_LENGTH, 7),
            (GL_UNPACK_SKIP_ROWS, 3),
            (GL_UNPACK_SKIP_PIXELS, 2),
        ] {
            glPixelStorei(ctx, p, v);
            ctx.memory.write::<i32>(out, -1);
            glGetIntegerv(ctx, p, out);
            assert_eq!(ctx.memory.read::<i32>(out), v, "{p:#x}");
        }
    });
}

/// Mesa main/drawpix.c _mesa_DrawPixels: a NULL pointer with no unpack buffer bound draws
/// nothing, without an error (review round 1 (d): guest page 0 was drawn). A rectangle wider
/// or taller than GL_MAX_TEXTURE_SIZE is refused with a faked! (review round 1 (e)): nothing
/// drawn, no error, no allocation of its full size.
#[test]
fn null_and_oversized() {
    crate::test_util::in_own_process(concat!(module_path!(), "::null_and_oversized"), || {
        let Some(mut ctx) = setup() else { return };
        let ctx = &mut ctx;
        clear(ctx);
        ctx.memory.write::<[u8; 4]>(0, [0, 255, 0, 255]);
        glRasterPos2f(ctx, 0., 0.);
        glDrawPixels(ctx, 1, 1, GL_RGBA, GL_UNSIGNED_BYTE, 0);
        assert_eq!(glGetError(ctx), 0);
        assert_eq!(pixel(32, 32), [0, 0, 0, 0]);
        ctx.memory.write::<[u8; 4]>(SCRATCH, [0, 255, 0, 255]);
        // 4096 rows of one pixel: taller than GL_MAX_TEXTURE_SIZE (2048).
        glPixelStorei(ctx, GL_UNPACK_ROW_LENGTH, 1);
        glRasterPos2f(ctx, -1., -1.);
        glDrawPixels(ctx, 1, 4096, GL_RGBA, GL_UNSIGNED_BYTE, SCRATCH);
        assert_eq!(glGetError(ctx), 0);
        assert_eq!(pixel(0, 0), [0, 0, 0, 0]);
    });
}

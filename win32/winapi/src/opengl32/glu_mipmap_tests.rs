//! gluBuild2DMipmaps' levels as the GL gets them, on the GL 1.x front and a real GLES 3 context
//! (EGL surfaceless; skipped without one). Expected values come from the GLU 1.3 specification
//! (section 3) and the Khronos man page of gluBuild2DMipmaps (image sizes, the average of four
//! or two texels), and from the OpenGL specification for GL_UNPACK_* (3.6.4). Each test runs in
//! a process of its own.

use super::front::{GL, Gl};
use super::render::Renderer;
use super::*;
use crate::glu32::gluBuild2DMipmaps;

const SCRATCH: u32 = 0x4000;
const IMAGE: u32 = 0x1_0000;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_NEAREST: i32 = 0x2600;
const GL_NEAREST_MIPMAP_NEAREST: i32 = 0x2700;
const GL_TEXTURE_WIDTH: u32 = 0x1000;
const GL_TEXTURE_HEIGHT: u32 = 0x1001;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_QUADS: u32 = 7;
const GL_RGB: u32 = 0x1907;
const GL_RGBA: u32 = 0x1908;
const GL_LUMINANCE: u32 = 0x1909;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_UNSIGNED_SHORT: u32 = 0x1403;
const GL_FLOAT: u32 = 0x1406;
const GL_UNSIGNED_SHORT_5_6_5: u32 = 0x8363;
const GL_UNPACK_SWAP_BYTES: u32 = 0x0cf0;
const GL_UNPACK_ROW_LENGTH: u32 = 0x0cf2;
const GL_UNPACK_SKIP_ROWS: u32 = 0x0cf3;
const GL_UNPACK_SKIP_PIXELS: u32 = 0x0cf4;
const GL_UNPACK_ALIGNMENT: u32 = 0x0cf5;
/// The window's side.
const SIDE: i32 = 64;

/// Runs `body` in a process of its own with a GL 1.x front on a 64x64 window and texture 1
/// bound. Nothing runs without EGL.
fn with_gl(name: &str, body: fn(&mut Context)) {
    crate::test_util::in_own_process(name, || {
        crate::kernel32::init_state(0, 0..0);
        let glc = match super::egl::create() {
            Ok(g) => g,
            Err(e) => {
                eprintln!("no EGL context, skipped: {e}");
                return;
            }
        };
        let r = Renderer::new(glc, SIDE as u32, SIDE as u32).expect("a renderer");
        GL.with_borrow_mut(|g| *g = Some(Gl::new(r)));
        let mut ctx = crate::test_util::context_of(8 << 20);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x60_0000);
        let ctx = &mut ctx;
        bind(ctx, 1);
        body(ctx);
    });
}

/// Binds a texture that is drawn with the nearest texel of the nearest level.
fn bind(ctx: &mut Context, name: u32) {
    glBindTexture(ctx, GL_TEXTURE_2D, name);
    glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
    glTexParameteri(
        ctx,
        GL_TEXTURE_2D,
        GL_TEXTURE_MIN_FILTER,
        GL_NEAREST_MIPMAP_NEAREST,
    );
}

/// A level's size, (0, 0) for one without an image.
fn size(ctx: &mut Context, level: i32) -> (i32, i32) {
    let mut get = |pname| {
        ctx.memory.write::<i32>(SCRATCH, 0);
        glGetTexLevelParameteriv(ctx, GL_TEXTURE_2D, level, pname, SCRATCH);
        ctx.memory.read::<i32>(SCRATCH)
    };
    (get(GL_TEXTURE_WIDTH), get(GL_TEXTURE_HEIGHT))
}

/// Every level's size, from level 0 to the last one with an image.
fn sizes(ctx: &mut Context) -> Vec<(i32, i32)> {
    let mut all = Vec::new();
    for level in 0..16 {
        let s = size(ctx, level);
        if s == (0, 0) {
            break;
        }
        all.push(s);
    }
    all
}

/// The RGB texels of a level no larger than the window, first row first. The quad's texture
/// coordinates put one texel of that level on each pixel, so the GL's level of detail (GL 1.1
/// spec 3.8.5) is that level exactly.
fn texels(ctx: &mut Context, level: i32) -> Vec<[u8; 3]> {
    let (w, h) = size(ctx, level);
    assert!(
        (1..=SIDE).contains(&w) && (1..=SIDE).contains(&h),
        "level {level}: {w}x{h}"
    );
    let (s, t) = (SIDE as f32 / w as f32, SIDE as f32 / h as f32);
    glClear(ctx, GL_COLOR_BUFFER_BIT);
    glEnable(ctx, GL_TEXTURE_2D);
    glColor4f(ctx, 1., 1., 1., 1.);
    glBegin(ctx, GL_QUADS);
    for (x, y) in [(0., 0.), (1., 0.), (1., 1.), (0., 1.)] {
        glTexCoord2f(ctx, s * x, t * y);
        glVertex2f(ctx, 2. * x - 1., 2. * y - 1.);
    }
    glEnd(ctx);
    glDisable(ctx, GL_TEXTURE_2D);
    let mut px = vec![0u8; (w * h * 4) as usize];
    GL.with_borrow_mut(|g| {
        let g = g.as_mut().unwrap();
        g.flush();
        g.r.read_rect(0, 0, w, h, &mut px)
    });
    px.chunks(4).map(|p| [p[0], p[1], p[2]]).collect()
}

/// gluBuild2DMipmaps of `image` (at IMAGE) as three components.
fn build(ctx: &mut Context, w: i32, h: i32, format: u32, ty: u32, image: &[u8]) {
    crate::guest::write_bytes(&mut ctx.memory, IMAGE, image);
    assert_eq!(
        gluBuild2DMipmaps(ctx, GL_TEXTURE_2D, 3, w, h, format, ty, IMAGE),
        0
    );
    assert_eq!(glGetError(ctx), 0);
}

/// Colours equal but for the rounding of an average.
fn assert_near(got: &[[u8; 3]], want: &[[u8; 3]]) {
    let near = got.len() == want.len()
        && std::iter::zip(got.as_flattened(), want.as_flattened()).all(|(a, b)| a.abs_diff(*b) < 2);
    assert!(near, "{got:?}, expected {want:?}");
}

const RED: [u8; 3] = [255, 0, 0];
const BLUE: [u8; 3] = [0, 0, 255];

/// Two red rows, then two blue rows: level 1 averages 2x2 texels, a red row and a blue row;
/// level 2 is the average of all.
#[test]
fn each_level_keeps_its_rows() {
    with_gl(
        concat!(module_path!(), "::each_level_keeps_its_rows"),
        |ctx| {
            let image: Vec<u8> = [RED, RED, BLUE, BLUE]
                .iter()
                .flat_map(|row| row.repeat(4))
                .collect();
            build(ctx, 4, 4, GL_RGB, GL_UNSIGNED_BYTE, &image);
            assert_eq!(sizes(ctx), [(4, 4), (2, 2), (1, 1)]);
            assert_near(&texels(ctx, 1), &[RED, RED, BLUE, BLUE]);
            assert_near(&texels(ctx, 2), &[[128, 0, 128]]);
        },
    );
}

/// GL_UNPACK_ALIGNMENT 4 (initial): rows of two RGB texels start every 8 bytes. With 1 they
/// start every 6.
#[test]
fn rows_start_at_the_unpack_alignment() {
    with_gl(
        concat!(module_path!(), "::rows_start_at_the_unpack_alignment"),
        |ctx| {
            const PAD: u8 = 0x99;
            let mut padded = [RED, RED].concat();
            padded.extend([PAD, PAD]);
            padded.extend([BLUE, BLUE].concat());
            build(ctx, 2, 2, GL_RGB, GL_UNSIGNED_BYTE, &padded);
            assert_near(&texels(ctx, 0), &[RED, RED, BLUE, BLUE]);
            assert_near(&texels(ctx, 1), &[[128, 0, 128]]);

            glPixelStorei(ctx, GL_UNPACK_ALIGNMENT, 1);
            let tight = [RED, RED, BLUE, BLUE].concat();
            build(ctx, 2, 2, GL_RGB, GL_UNSIGNED_BYTE, &tight);
            assert_near(&texels(ctx, 0), &[RED, RED, BLUE, BLUE]);
            assert_near(&texels(ctx, 1), &[[128, 0, 128]]);
        },
    );
}

/// GL_UNPACK_ROW_LENGTH, SKIP_ROWS and SKIP_PIXELS choose a part of a larger image, for every
/// level; the program finds its unpack state as it left it.
#[test]
fn a_part_of_an_image() {
    with_gl(concat!(module_path!(), "::a_part_of_an_image"), |ctx| {
        // 6x5 RGB, rows of 20 bytes, the part at row 3, texel 1.
        let mut image = vec![0x99u8; 5 * 20];
        for (row, color) in [(3, RED), (4, BLUE)] {
            let at = row * 20 + 3;
            image[at..at + 6].copy_from_slice(&[color, color].concat());
        }
        let state = [
            (GL_UNPACK_ROW_LENGTH, 6),
            (GL_UNPACK_SKIP_ROWS, 3),
            (GL_UNPACK_SKIP_PIXELS, 1),
        ];
        for (pname, value) in state {
            glPixelStorei(ctx, pname, value);
        }
        build(ctx, 2, 2, GL_RGB, GL_UNSIGNED_BYTE, &image);
        assert_near(&texels(ctx, 0), &[RED, RED, BLUE, BLUE]);
        assert_near(&texels(ctx, 1), &[[128, 0, 128]]);
        for (pname, value) in state.into_iter().chain([(GL_UNPACK_ALIGNMENT, 4)]) {
            glGetIntegerv(ctx, pname, SCRATCH);
            assert_eq!(ctx.memory.read::<i32>(SCRATCH), value, "{pname:#x}");
        }
    });
}

/// "Scaled to the nearest power of 2"; "if width or height is exactly between powers of 2, the
/// image is scaled up"; the man page's own example is 57x23, scaled to 64x16.
#[test]
fn a_size_not_a_power_of_two_is_scaled() {
    with_gl(
        concat!(module_path!(), "::a_size_not_a_power_of_two_is_scaled"),
        |ctx| {
            for (name, (w, h, w0, h0)) in
                std::iter::zip(1.., [(57, 23, 64, 16), (100, 60, 128, 64), (3, 3, 4, 4)])
            {
                bind(ctx, name);
                let grey = vec![0x80u8; w as usize * h as usize * 4];
                build(ctx, w, h, GL_RGBA, GL_UNSIGNED_BYTE, &grey);
                let levels = sizes(ctx);
                assert_eq!(levels[0], (w0, h0), "{w}x{h}");
                assert_eq!(levels.last(), Some(&(1, 1)), "{w}x{h}");
                assert_eq!(levels.len(), w0.ilog2() as usize + 1, "{w}x{h}");
                let last = levels.len() as i32 - 1;
                for level in last - 3..=last {
                    if level < 0 {
                        continue;
                    }
                    for texel in texels(ctx, level) {
                        assert_eq!(texel, [0x80; 3], "{w}x{h} level {level}");
                    }
                }
            }
        },
    );
}

/// A side above GL_MAX_TEXTURE_SIZE: "both dimensions are continually halved until it fits".
#[test]
fn a_size_above_the_maximum_is_halved() {
    with_gl(
        concat!(module_path!(), "::a_size_above_the_maximum_is_halved"),
        |ctx| {
            const GL_MAX_TEXTURE_SIZE: u32 = 0x0d33;
            glGetIntegerv(ctx, GL_MAX_TEXTURE_SIZE, SCRATCH);
            let max = ctx.memory.read::<i32>(SCRATCH);
            let w = 2 * max;
            let grey = vec![0x80u8; w as usize * 4 * 4];
            build(ctx, w, 4, GL_RGBA, GL_UNSIGNED_BYTE, &grey);
            let levels = sizes(ctx);
            assert_eq!(levels[..3], [(max, 2), (max / 2, 1), (max / 4, 1)]);
            assert_eq!(levels.last(), Some(&(1, 1)));
            let last = levels.len() as i32 - 1;
            assert_eq!(texels(ctx, last), [[0x80; 3]]);
        },
    );
}

/// Types other than GL_UNSIGNED_BYTE: every level, with the values the OpenGL specification
/// converts them to (table 2.6). GL_UNPACK_SWAP_BYTES swaps a two-byte component.
#[test]
fn every_type_builds_every_level() {
    with_gl(
        concat!(module_path!(), "::every_type_builds_every_level"),
        |ctx| {
            // Luminance rows 1, 1, 0, 0.
            let rows = [1u8, 1, 0, 0];
            let white = [255; 3];
            let black = [0; 3];
            let shorts: Vec<u8> = rows.iter().flat_map(|&v| [v * 0xff; 2].repeat(4)).collect();
            let floats: Vec<u8> = rows
                .iter()
                .flat_map(|&v| f32::from(v).to_le_bytes().repeat(4))
                .collect();
            for (ty, image) in [(GL_UNSIGNED_SHORT, &shorts), (GL_FLOAT, &floats)] {
                build(ctx, 4, 4, GL_LUMINANCE, ty, image);
                assert_eq!(sizes(ctx), [(4, 4), (2, 2), (1, 1)], "{ty:#x}");
                assert_near(&texels(ctx, 1), &[white, white, black, black]);
                assert_near(&texels(ctx, 2), &[[128; 3]]);
            }
            // 5_6_5: red in the high bits, blue in the low ones.
            let packed: Vec<u8> = [0xf800u16, 0xf800, 0x001f, 0x001f]
                .iter()
                .flat_map(|v| v.to_le_bytes().repeat(4))
                .collect();
            build(ctx, 4, 4, GL_RGB, GL_UNSIGNED_SHORT_5_6_5, &packed);
            assert_near(&texels(ctx, 1), &[RED, RED, BLUE, BLUE]);

            glPixelStorei(ctx, GL_UNPACK_SWAP_BYTES, 1);
            let swapped = [0x80u8, 0x00].repeat(16);
            build(ctx, 4, 4, GL_LUMINANCE, GL_UNSIGNED_SHORT, &swapped);
            assert_near(&texels(ctx, 1), &[[0x80; 3]; 4]);
        },
    );
}

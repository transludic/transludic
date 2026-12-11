//! Colour-index texture images (GL_COLOR_INDEX with GL_BITMAP or integer types) unpacked and
//! converted by the index arithmetic and the I_TO_R/G/B/A maps (GL 1.1 spec 3.6.3, 3.8.1;
//! piglit gl-1.1-read-pixels-after-display-list). Expected values come from the specification
//! (cited at each check), never from this implementation's output. The GL tests run on a real
//! GLES 3 context (EGL surfaceless; skipped without one), each in a process of its own.

use super::front::{GL, Gl};
use super::render::Renderer;
use super::unpack::{self, Store};
use super::*;

const SCRATCH: u32 = 0x4000;
const GL_COLOR_INDEX: u32 = 0x1900;
const GL_BITMAP: u32 = 0x1a00;
const GL_UNSIGNED_BYTE: u32 = 0x1401;
const GL_BYTE: u32 = 0x1400;
const GL_TEXTURE_2D: u32 = 0x0de1;
const GL_RGBA: i32 = 0x1908;
const GL_TEXTURE_MIN_FILTER: u32 = 0x2801;
const GL_TEXTURE_MAG_FILTER: u32 = 0x2800;
const GL_NEAREST: i32 = 0x2600;
const GL_QUADS: u32 = 7;
const GL_COLOR_BUFFER_BIT: u32 = 0x4000;
const GL_COMPILE: u32 = 0x1300;
const GL_INDEX_OFFSET: u32 = 0x0d13;
const GL_PIXEL_MAP_I_TO_R: u32 = 0x0c72;
const GL_UNPACK_ALIGNMENT: u32 = 0x0cf5;

// ---- Unpacking (GL 1.1 spec 3.6.3, "Unpacking").

/// GL_BITMAP: one bit per index, the first pixel in the most significant bit (UNPACK_LSB_FIRST
/// FALSE); rows of ceil(width / 8) bytes padded to the alignment; skip_pixels in bits.
#[test]
fn bitmap_indexes() {
    let s = Store::default();
    // 10 pixels per row at alignment 4: 2 bytes, padded to 4.
    let data = [
        0b1010_0000,
        0b0100_0000,
        0xff,
        0xff,
        0b0000_0001,
        0b1000_0000,
        0,
        0,
    ];
    let v = unpack::indexes(&data, 10, 2, GL_BITMAP, 4, &s).unwrap();
    assert_eq!(&v[..10], &[1, 0, 1, 0, 0, 0, 0, 0, 0, 1]);
    assert_eq!(&v[10..], &[0, 0, 0, 0, 0, 0, 0, 1, 1, 0]);
    assert_eq!(unpack::index_bytes(10, 2, GL_BITMAP, 4, &s), Some(6));
    // GL_UNPACK_SKIP_PIXELS 3: the row starts at bit 3.
    let s = Store {
        skip_pixels: 3,
        ..Store::default()
    };
    let v = unpack::indexes(&[0b0001_0110], 4, 1, GL_BITMAP, 1, &s).unwrap();
    assert_eq!(v, [1, 0, 1, 1]);
    // Past the data: None.
    assert_eq!(
        unpack::indexes(&[0], 9, 1, GL_BITMAP, 1, &Store::default()),
        None
    );
}

/// Integer types: the element's value (GL_BYTE as two's complement, as Mesa's
/// extract_uint_indexes casts it to GLuint); rows padded to the alignment.
#[test]
fn integer_indexes() {
    let s = Store::default();
    let v = unpack::indexes(&[1, 2, 3, 9, 4, 5, 6, 9], 3, 2, GL_UNSIGNED_BYTE, 4, &s).unwrap();
    assert_eq!(v, [1, 2, 3, 4, 5, 6]);
    let v = unpack::indexes(&[0xff], 1, 1, GL_BYTE, 1, &s).unwrap();
    assert_eq!(v, [u32::MAX]);
}

// ---- Textures (3.8.1) through the index maps (3.6.3, "Index Lookup").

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

/// The I_TO_R, _G, _B and _A maps of size 2: index 0 is blue, index 1 red (the piglit test's).
fn two_entry_maps(ctx: &mut Context) {
    let maps: [[f32; 2]; 4] = [[0., 1.], [0., 0.], [1., 0.], [1., 1.]];
    for (i, m) in maps.iter().enumerate() {
        ctx.memory.write::<[f32; 2]>(SCRATCH + 0x100, *m);
        glPixelMapfv(ctx, GL_PIXEL_MAP_I_TO_R + i as u32, 2, SCRATCH + 0x100);
    }
}

/// A 1x1 GL_COLOR_INDEX/GL_BITMAP texture image from the byte `b`.
fn bitmap_texture(ctx: &mut Context, b: u8) {
    ctx.memory.write::<u8>(SCRATCH, b);
    glTexImage2D(
        ctx,
        GL_TEXTURE_2D,
        0,
        GL_RGBA,
        1,
        1,
        0,
        GL_COLOR_INDEX,
        GL_BITMAP,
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

/// A GL_BITMAP texel's bit is its index, looked up in the I_TO_* maps: the most significant
/// bit 1 is red, 0 blue (3.6.3, "Index Lookup" for an RGBA destination). Before the fix the
/// upload was refused ("texture format 0x1900/0x1a00 not supported") and the quad was black.
#[test]
fn bitmap_texture_through_maps() {
    crate::test_util::in_own_process(
        concat!(module_path!(), "::bitmap_texture_through_maps"),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            glPixelStorei(ctx, GL_UNPACK_ALIGNMENT, 1);
            two_entry_maps(ctx);
            glBindTexture(ctx, GL_TEXTURE_2D, 1);
            glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            bitmap_texture(ctx, 0x8f);
            assert_eq!(draw(ctx), [255, 0, 0, 255], "index 1: red");
            bitmap_texture(ctx, 0x70);
            assert_eq!(draw(ctx), [0, 0, 255, 255], "index 0: blue");
            // GL_INDEX_OFFSET 1 (3.6.3 "Arithmetic on Indices"): 0 + 1 is 1, red; 1 + 1 is 2,
            // which the size-2 map masks to 0, blue.
            glPixelTransferi(ctx, GL_INDEX_OFFSET, 1);
            bitmap_texture(ctx, 0x70);
            assert_eq!(draw(ctx), [255, 0, 0, 255], "index 0 + 1");
            bitmap_texture(ctx, 0x8f);
            assert_eq!(draw(ctx), [0, 0, 255, 255], "index 1 + 1, masked");
        },
    );
}

/// A compiled glTexImage2D keeps its indices and converts them when the list runs, with the
/// index maps of that time (5.4: pixel transfer applies at execution; Mesa main/dlist.c
/// save_TexImage2D stores the unpacked image).
#[test]
fn compiled_index_texture_uses_maps_at_execution() {
    crate::test_util::in_own_process(
        concat!(
            module_path!(),
            "::compiled_index_texture_uses_maps_at_execution"
        ),
        || {
            let Some(mut ctx) = setup() else { return };
            let ctx = &mut ctx;
            glPixelStorei(ctx, GL_UNPACK_ALIGNMENT, 1);
            glBindTexture(ctx, GL_TEXTURE_2D, 1);
            glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MIN_FILTER, GL_NEAREST);
            glTexParameteri(ctx, GL_TEXTURE_2D, GL_TEXTURE_MAG_FILTER, GL_NEAREST);
            glNewList(ctx, 1, GL_COMPILE);
            bitmap_texture(ctx, 0x80);
            glEndList(ctx);
            // The pixels change after compiling: the list has its own copy.
            ctx.memory.write::<u8>(SCRATCH, 0);
            two_entry_maps(ctx);
            glCallList(ctx, 1);
            assert_eq!(
                draw(ctx),
                [255, 0, 0, 255],
                "index 1 through the maps set later"
            );
        },
    );
}

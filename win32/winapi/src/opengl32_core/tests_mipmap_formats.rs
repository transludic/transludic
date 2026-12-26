//! gluBuild2DMipmaps into textures of other formats than eight bits a component, with a core
//! context current: testdata/mipmap_formats.wine.txt, the output of deusex-web's
//! tools/wineprobe/glu32_stored_as_given.c under Wine 12. A real GLES 3 context (EGL
//! surfaceless; skipped without one).

#![cfg(not(target_family = "wasm"))]

use glow::HasContext;

use super::*;
use crate::glu32::gluBuild2DMipmaps;

const RECORDING: &str = include_str!("testdata/mipmap_formats.wine.txt");
const IMAGE: u32 = 0x1_0000;
const NAME: u32 = 0x8000;
const TEX_2D: u32 = 0x0de1;
const RGB: u32 = 0x1907;
const RGBA: u32 = 0x1908;

/// Runs `body` in a process of its own with a core context current.
fn with_core(name: &str, body: fn(&mut Context)) {
    crate::test_util::in_own_process(name, || {
        crate::kernel32::init_state(0, 0..0);
        let gl = match crate::opengl32::egl::create() {
            Ok(gl) => gl,
            Err(e) => {
                eprintln!("no EGL context, skipped: {e}");
                return;
            }
        };
        let r = Renderer::new(gl, 64, 64).expect("a renderer");
        CORE.set(Some(Core::new(&r)));
        crate::opengl32::GL.set(Some(crate::opengl32::Gl::new(r)));
        ACTIVE.set(true);
        let mut ctx = crate::test_util::context_of(8 << 20);
        crate::kernel32::lock().process_heap = crate::heap::Heap::new(0x20_0000, 0x40_0000);
        body(&mut ctx);
    });
}

/// The first texel of a level of the bound texture, "none" for a level that can't be read.
fn texel(level: i32) -> String {
    with(|c, r| {
        let name = c.unit_tex.get(&(c.active_unit, TEX_2D)).copied();
        name.and_then(|name| c.edit_texture(&r.gl, name));
        let gl = &r.gl;
        // SAFETY: reads one texel of the texture just bound into a buffer of its size.
        unsafe {
            let bound = gl.get_parameter_i32(glow::TEXTURE_BINDING_2D) as u32;
            let texture = std::num::NonZeroU32::new(bound).map(glow::NativeTexture);
            let fb = gl.create_framebuffer().unwrap();
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                TEX_2D,
                texture,
                level,
            );
            if gl.check_framebuffer_status(glow::FRAMEBUFFER) != glow::FRAMEBUFFER_COMPLETE {
                return "none".to_string();
            }
            let float = gl.get_framebuffer_attachment_parameter_i32(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::FRAMEBUFFER_ATTACHMENT_COMPONENT_TYPE,
            ) == glow::FLOAT as i32;
            let texel: [f32; 4] = if float {
                let mut px = [0u8; 16];
                let into = glow::PixelPackData::Slice(Some(&mut px));
                gl.read_pixels(0, 0, 1, 1, RGBA, glow::FLOAT, into);
                std::array::from_fn(|i| f32::from_le_bytes(*px[4 * i..].first_chunk().unwrap()))
            } else {
                let mut px = [0u8; 4];
                let into = glow::PixelPackData::Slice(Some(&mut px));
                gl.read_pixels(0, 0, 1, 1, RGBA, glow::UNSIGNED_BYTE, into);
                px.map(|v| f32::from(v) / 255.)
            };
            // (To 1/100, so that the eight bits' 0.502 is the recording's 0.50.)
            texel.map(|v| format!("{v:.2}")).join(" ")
        }
    })
}

/// The recording's value for `what`.
fn recorded(what: &str) -> &'static str {
    RECORDING
        .lines()
        .find_map(|l| l.strip_prefix(what)?.strip_prefix(": "))
        .unwrap()
}

/// A recorded case: its name, the internal format, the image's format and type, the image.
type Case<'a> = (&'a str, i32, u32, u32, &'a [u8]);

/// Builds each case's 4 by 4 image into a new texture and compares its levels.
fn check(ctx: &mut Context, cases: &[Case]) {
    let mut wrong = Vec::new();
    for &(what, internal, format, ty, image) in cases {
        crate::opengl32::glGenTextures(ctx, 1, NAME);
        let name = ctx.memory.read::<u32>(NAME);
        crate::opengl32::glBindTexture(ctx, TEX_2D, name);
        assert!(crate::guest::write_bytes(&mut ctx.memory, IMAGE, image));
        let r = gluBuild2DMipmaps(ctx, TEX_2D, internal, 4, 4, format, ty, IMAGE);
        let got = format!("{r} / {} / {} / {}", texel(0), texel(1), texel(2));
        let want = recorded(what);
        if got != want {
            wrong.push(format!("{what}: {got}, recorded {want}"));
        }
    }
    let count = (wrong.len(), cases.len());
    assert!(wrong.is_empty(), "{} of {}: {wrong:#?}", count.0, count.1);
}

#[test]
fn the_levels_hold_the_images_colour() {
    with_core(
        concat!(module_path!(), "::the_levels_hold_the_images_colour"),
        |ctx| {
            let floats: Vec<u8> = [0.25f32, 0.5, 0.75, 1.]
                .repeat(16)
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect();
            let red = 0xf800u16.to_le_bytes().repeat(16);
            check(
                ctx,
                &[
                    ("RGBA32F from floats", 0x8814, RGBA, 0x1406, &floats),
                    ("RGBA8 from floats", 0x8058, RGBA, 0x1406, &floats),
                    ("RGB565 from 5_6_5", 0x8d62, RGB, 0x8363, &red),
                ],
            );
        },
    );
}

/// A packed type of another format.
#[test]
fn a_packed_type_of_another_format() {
    with_core(
        concat!(module_path!(), "::a_packed_type_of_another_format"),
        |ctx| {
            let r = gluBuild2DMipmaps(ctx, TEX_2D, 0x8058, 4, 4, RGBA, 0x8032, IMAGE);
            assert_eq!(r.to_string(), recorded("RGBA from 3_3_2"));
        },
    );
}

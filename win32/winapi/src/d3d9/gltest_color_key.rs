//! Direct3D immediate mode's colour key in the fixed-function fragment shader, on a real GLES 3
//! context (skipped without EGL). Expected behaviour from Wine's dlls/ddraw/tests/ddraw1.c
//! test_colorkey_precision: a texel equal to the key (in the texture's own format) is discarded,
//! its neighbours one step away are drawn; Wine's shader: glsl_shader.c
//! shader_glsl_generate_colour_key_test.

use super::ffp;
use super::gltest::{context, draw_quad, f32s, ffp_attribs, link, test_texture};
use crate::d3dim::float_color_key;
use crate::ddraw::ddraw::ColorKey;
use crate::ddraw::types::DDPIXELFORMAT;
use glow::HasContext;

const X8R8G8B8: DDPIXELFORMAT = DDPIXELFORMAT {
    dwSize: 32,
    dwFlags: 0x40, // DDPF_RGB
    dwFourCC: 0,
    dwRGBBitCount: 32,
    dwRBitMask: 0x00ff_0000,
    dwGBitMask: 0x0000_ff00,
    dwBBitMask: 0x0000_00ff,
    dwRGBAlphaBitMask: 0,
};

/// Draws test_texture's 8x8 texels 1:1 with stage 0 modulating the texture by white and the
/// colour key `key` (an X8R8G8B8 value); returns the RGBA8 target (cleared to magenta).
fn draw_keyed(gl: &glow::Context, key: u32) -> (Vec<u8>, Vec<u8>) {
    let vk = ffp::VsKey {
        rhw: true,
        diffuse: true,
        color_bgra: 1,
        tex_sets: 1,
        tex_dims: [2; 8],
        texgen: [0, 1, 2, 3, 4, 5, 6, 7],
        ..Default::default()
    };
    let mut pk = ffp::PsKey {
        count: 1,
        color_key: true,
        ..Default::default()
    };
    pk.stages[0] = ffp::Stage {
        cop: ffp::top::MODULATE,
        carg: [0, ffp::ta::TEXTURE, ffp::ta::DIFFUSE],
        aop: ffp::top::SELECTARG1,
        aarg: [0, ffp::ta::TEXTURE, 0],
        ..Default::default()
    };
    let ck = float_color_key(
        &X8R8G8B8,
        ColorKey {
            low: key,
            high: key,
        },
    )
    .unwrap();
    unsafe {
        let (tex, texels) = test_texture(gl);
        let p = link(gl, &ffp::vertex(&vk), &ffp::fragment(&pk), &ffp_attribs()).unwrap();
        gl.use_program(Some(p));
        let l = gl.get_uniform_location(p, "u_colorkey");
        gl.uniform_4_f32_slice(l.as_ref(), &ck);
        let mut verts = Vec::new();
        for (x, y, u, v) in [
            (-0.5, -0.5, 0.0, 0.0),
            (7.5, -0.5, 1.0, 0.0),
            (-0.5, 7.5, 0.0, 1.0),
            (7.5, 7.5, 1.0, 1.0),
        ] {
            verts.extend(f32s(&[x, y, 0.5, 1.0]));
            verts.extend([0xff, 0xff, 0xff, 0xff]);
            verts.extend(f32s(&[u, v]));
        }
        let attribs = [
            (ffp::attr::POSITION, 4, glow::FLOAT, false, 0),
            (ffp::attr::DIFFUSE, 4, glow::UNSIGNED_BYTE, true, 16),
            (ffp::attr::TEXCOORD0, 2, glow::FLOAT, false, 20),
        ];
        (draw_quad(gl, p, &verts, &attribs, 28, tex), texels)
    }
}

/// test_texture's texel `i` as an X8R8G8B8 value.
fn xrgb(texels: &[u8], i: usize) -> u32 {
    let t = &texels[i * 4..i * 4 + 4];
    (t[0] as u32) << 16 | (t[1] as u32) << 8 | t[2] as u32
}

#[test]
fn colour_keyed_texel_is_discarded_and_its_neighbours_drawn() {
    let Some(gl) = context() else { return };
    let (_, texels) = unsafe { test_texture(&gl) };
    let key = xrgb(&texels, 10);
    let (out, texels) = draw_keyed(&gl, key);
    for i in 0..64 {
        let (o, t) = (&out[i * 4..i * 4 + 4], &texels[i * 4..i * 4 + 4]);
        if i == 10 {
            assert_eq!(o, [0xff, 0, 0xff, 0xff], "keyed texel {i} drawn: {o:?}");
        } else {
            assert_eq!(o, t, "texel {i}");
        }
    }
    // One 8-bit step off the texel in any channel: drawn (ddraw1.c test_colorkey_precision).
    for step in [0x01_0000, 0x0100, 0x01] {
        for k in [key + step, key - step] {
            let (out, texels) = draw_keyed(&gl, k);
            assert_eq!(&out[40..44], &texels[40..44], "key {k:#x}");
        }
    }
}

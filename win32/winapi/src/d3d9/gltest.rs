//! Tests on a real GLES 3 context (EGL surfaceless, as native runs use): every generated
//! shader variant must compile and link, and a 1:1 quad must reproduce its texture exactly
//! through both the fixed-function and the translated path (pixel centers, orientation,
//! D3DCOLOR order). Skipped when no EGL device is available.
//!
//! THESEUS_D3D9_SHADERS=<dir> also translates and compiles every *.bin there (bytecode dumped
//! with THESEUS_D3D9_DUMP; game data, so not part of the repository).

use super::shader::{self, asm::*, op, reg, srcmod, usage};
use super::{ffp, glsl};
use glow::HasContext;

pub(super) fn context() -> Option<glow::Context> {
    match crate::opengl32::egl::create() {
        Ok(gl) => Some(gl),
        Err(e) => {
            eprintln!("no EGL context, skipped: {e}");
            None
        }
    }
}

pub(super) unsafe fn link(
    gl: &glow::Context,
    vs: &str,
    fs: &str,
    attribs: &[(&str, u32)],
) -> Result<glow::Program, String> {
    unsafe {
        let p = gl.create_program()?;
        for (kind, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
            let s = gl.create_shader(kind)?;
            gl.shader_source(s, src);
            gl.compile_shader(s);
            if !gl.get_shader_compile_status(s) {
                return Err(format!("{}\n{src}", gl.get_shader_info_log(s)));
            }
            gl.attach_shader(p, s);
        }
        for (n, l) in attribs {
            gl.bind_attrib_location(p, *l, n);
        }
        gl.link_program(p);
        if !gl.get_program_link_status(p) {
            return Err(format!("{}\n{vs}\n{fs}", gl.get_program_info_log(p)));
        }
        Ok(p)
    }
}

pub(super) fn ffp_attribs() -> Vec<(&'static str, u32)> {
    ffp::ATTRIB_NAMES.to_vec()
}

fn ps_variants() -> Vec<ffp::PsKey> {
    let mut v = Vec::new();
    let st = |cop: u8, a1: u8, a2: u8, a0: u8| ffp::Stage {
        cop,
        carg: [a0, a1, a2],
        aop: cop,
        aarg: [a0, a1, a2],
        ..Default::default()
    };
    for cop in 2..=26u8 {
        let mut k = ffp::PsKey::default();
        k.count = 2;
        k.stages[0] = st(
            cop,
            ffp::ta::TEXTURE | ffp::ta::COMPLEMENT,
            ffp::ta::DIFFUSE,
            ffp::ta::TFACTOR,
        );
        k.stages[1] = st(
            ffp::top::MODULATE,
            ffp::ta::TEXTURE,
            ffp::ta::CURRENT | ffp::ta::ALPHAREPLICATE,
            ffp::ta::CONSTANT,
        );
        k.stages[1].temp = cop % 2 == 0;
        k.stages[1].tex_type = (cop % 3) as u8;
        k.stages[1].projected = [0, 2, 3, 4][cop as usize % 4];
        k.stages[1].fixup = cop % 3;
        k.specular_add = cop % 2 == 1;
        k.common.alpha_func = cop % 9;
        k.common.fog = cop % 5;
        v.push(k);
    }
    v
}

fn vs_variants() -> Vec<ffp::VsKey> {
    let mut v = Vec::new();
    for i in 0..12u8 {
        let mut k = ffp::VsKey {
            rhw: i == 0,
            normal: i % 2 == 0,
            diffuse: i % 3 != 0,
            specular: i % 4 == 0,
            color_bgra: i % 4,
            tex_sets: i % 9,
            tex_dims: [1, 2, 3, 4, 2, 2, 2, 2],
            lighting: i % 2 == 1,
            local_viewer: i % 3 == 0,
            normalize: i % 5 == 0,
            specular_enable: i % 2 == 0,
            mcs: [i % 3, (i + 1) % 3, (i + 2) % 3, 0],
            fog: i % 6,
            range_fog: i % 4 == 1,
            point_size: i % 7 == 0,
            ..Default::default()
        };
        for s in 0..8 {
            k.texgen[s] = ((i as usize + s) % 5) as u8 * 16 | s as u8;
            k.tex_transform[s] = ((i as usize + s) % 5) as u8;
        }
        k.lights = [3, 1, 2, (i % 4), 0, 0, 0, 0];
        v.push(k);
    }
    v
}

#[test]
fn generated_shaders_compile() {
    let Some(gl) = context() else { return };
    unsafe {
        for vk in vs_variants() {
            let ps = ffp::fragment(&ps_variants()[0]);
            link(&gl, &ffp::vertex(&vk), &ps, &ffp_attribs())
                .unwrap_or_else(|e| panic!("{vk:?}: {e}"));
        }
        let vs = ffp::vertex(&vs_variants()[1]);
        for pk in ps_variants() {
            link(&gl, &vs, &ffp::fragment(&pk), &ffp_attribs())
                .unwrap_or_else(|e| panic!("{pk:?}: {e}"));
        }
        // Translated halves, alone and mixed with fixed-function ones.
        let tvs = glsl::vertex(
            &shader::parse(&glsl::tests::vs11()).unwrap(),
            glsl::VsKey {
                color_inputs: 2,
                ..Default::default()
            },
        )
        .unwrap();
        let attribs: Vec<(String, u32)> = tvs
            .inputs
            .iter()
            .map(|&(r, _, _)| (format!("vs_in{r}"), r as u32))
            .collect();
        let attribs: Vec<(&str, u32)> = attribs.iter().map(|(n, l)| (n.as_str(), *l)).collect();
        let mut key = glsl::PsKey::default();
        key.tex_types[1] = 1;
        key.fixups[0] = 1;
        key.common = glsl::FragCommon {
            alpha_func: 4,
            fog: 1,
            ..Default::default()
        };
        let tps = glsl::pixel(&shader::parse(&glsl::tests::ps11()).unwrap(), key).unwrap();
        link(&gl, &tvs.glsl, &tps.glsl, &attribs).unwrap();
        link(&gl, &tvs.glsl, &ffp::fragment(&ps_variants()[3]), &attribs).unwrap();
        link(
            &gl,
            &ffp::vertex(&vs_variants()[2]),
            &tps.glsl,
            &ffp_attribs(),
        )
        .unwrap();
    }
}

/// Translate a shader and link it with a fixed-function partner stage.
fn compile_shader(gl: &glow::Context, bytes: &[u8]) -> Result<String, String> {
    let sh = shader::parse(&shader::tokens(bytes))?;
    unsafe {
        if sh.version.stage == shader::Stage::Vertex {
            let t = glsl::vertex(&sh, glsl::VsKey::default())?;
            let attribs: Vec<(String, u32)> = t
                .inputs
                .iter()
                .map(|&(r, _, _)| (format!("vs_in{r}"), r as u32))
                .collect();
            let attribs: Vec<(&str, u32)> = attribs.iter().map(|(n, l)| (n.as_str(), *l)).collect();
            let fs = ffp::fragment(&ps_variants()[0]);
            link(gl, &t.glsl, &fs, &attribs)?;
            Ok(t.glsl)
        } else {
            let t = glsl::pixel(&sh, glsl::PsKey::default())?;
            let vs = ffp::vertex(&vs_variants()[0]);
            link(gl, &vs, &t.glsl, &ffp_attribs())?;
            Ok(t.glsl)
        }
    }
}

#[test]
fn dumped_shaders_compile() {
    let Some(dir) = envvar::var_os("THESEUS_D3D9_SHADERS") else {
        return;
    };
    let Some(gl) = context() else { return };
    let mut n = 0;
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let bytes = std::fs::read(e.path()).unwrap();
        let g = compile_shader(&gl, &bytes).unwrap_or_else(|err| panic!("{:?}: {err}", e.path()));
        eprintln!("{:?}:\n{g}", e.path());
        n += 1;
    }
    eprintln!("{n} shaders compiled");
}

/// The shaders of compiled effects (fx_2_0, from vkd3d-shader at ingest): the test effect's,
/// and with THESEUS_FX_TEST_DIR=<dir>, every *.fxo's there (an effect store: game data).
#[test]
fn effect_shaders_compile() {
    use crate::d3dx9_27::fx::{Effect, PT_PIXELSHADER, PT_VERTEXSHADER};
    let Some(gl) = context() else { return };
    let mut effects = vec![("tiny".to_string(), crate::d3dx9_27::tests::TINY.to_vec())];
    if let Some(dir) = envvar::var_os("THESEUS_FX_TEST_DIR") {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().extension().is_some_and(|x| x == "fxo") {
                effects.push((
                    e.path().display().to_string(),
                    std::fs::read(e.path()).unwrap(),
                ));
            }
        }
    }
    let (mut n, mut failed) = (0, Vec::new());
    for (name, data) in &effects {
        let fx = Effect::parse(data).unwrap_or_else(|e| panic!("{name}: {}", e.0));
        for (id, o) in fx.objects.iter().enumerate() {
            let shader = o
                .param
                .is_some_and(|p| matches!(fx.params[p].ty, PT_VERTEXSHADER | PT_PIXELSHADER));
            if !shader || o.data.len() < 4 {
                continue;
            }
            n += 1;
            if let Err(e) = compile_shader(&gl, &o.data) {
                failed.push(format!("{name} object {id}: {e}"));
            }
        }
    }
    eprintln!(
        "{n} effect shaders from {} effects compiled, {} failed",
        effects.len(),
        failed.len()
    );
    assert!(failed.is_empty(), "{}", failed.join("\n\n"));
}

/// Draw `verts` (with `stride` bytes per vertex and the given attributes) as a triangle strip
/// into an 8x8 RGBA8 target with `tex` bound on unit 0; return the target's pixels, row 0
/// first (Direct3D's top row: frames are drawn flipped).
pub(super) unsafe fn draw_quad(
    gl: &glow::Context,
    program: glow::Program,
    verts: &[u8],
    attribs: &[(u32, i32, u32, bool, i32)],
    stride: i32,
    tex: glow::Texture,
) -> Vec<u8> {
    unsafe {
        let rt = gl.create_texture().unwrap();
        gl.bind_texture(glow::TEXTURE_2D, Some(rt));
        gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, 8, 8);
        let fb = gl.create_framebuffer().unwrap();
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(rt),
            0,
        );
        gl.viewport(0, 0, 8, 8);
        gl.clear_color(1.0, 0.0, 1.0, 1.0);
        gl.clear(glow::COLOR_BUFFER_BIT);
        gl.use_program(Some(program));
        let set4 = |name: &str, v: [f32; 4]| {
            let l = gl.get_uniform_location(program, name);
            gl.uniform_4_f32(l.as_ref(), v[0], v[1], v[2], v[3]);
        };
        set4("u_posfix", [1.0 / 8.0, 1.0 / 8.0, 0.0, 0.0]);
        set4("u_screen", [0.0, 0.0, 2.0 / 8.0, -2.0 / 8.0]);
        let l = gl.get_uniform_location(program, "s0");
        gl.uniform_1_i32(l.as_ref(), 0);
        gl.active_texture(glow::TEXTURE0);
        gl.bind_texture(glow::TEXTURE_2D, Some(tex));
        let vao = gl.create_vertex_array().unwrap();
        gl.bind_vertex_array(Some(vao));
        let vb = gl.create_buffer().unwrap();
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(vb));
        gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, verts, glow::STATIC_DRAW);
        for &(loc, size, ty, norm, off) in attribs {
            gl.enable_vertex_attrib_array(loc);
            gl.vertex_attrib_pointer_f32(loc, size, ty, norm, stride, off);
        }
        gl.draw_arrays(glow::TRIANGLE_STRIP, 0, 4);
        let mut out = vec![0u8; 8 * 8 * 4];
        gl.read_pixels(
            0,
            0,
            8,
            8,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelPackData::Slice(Some(&mut out)),
        );
        out
    }
}

/// An 8x8 texture of distinct texels, row 0 first.
pub(super) unsafe fn test_texture(gl: &glow::Context) -> (glow::Texture, Vec<u8>) {
    let texels: Vec<u8> = (0..64u32)
        .flat_map(|i| {
            [
                (i * 4) as u8,
                (255 - i * 3) as u8,
                (i * 37 % 256) as u8,
                255,
            ]
        })
        .collect();
    unsafe {
        let t = gl.create_texture().unwrap();
        gl.bind_texture(glow::TEXTURE_2D, Some(t));
        gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::RGBA8, 8, 8);
        gl.tex_sub_image_2d(
            glow::TEXTURE_2D,
            0,
            0,
            0,
            8,
            8,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(&texels)),
        );
        for (p, v) in [
            (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
            (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
        }
        (t, texels)
    }
}

pub(super) fn f32s(v: &[f32]) -> Vec<u8> {
    v.iter().flat_map(|x| x.to_le_bytes()).collect()
}

#[test]
fn rhw_quad_is_pixel_exact() {
    let Some(gl) = context() else { return };
    unsafe {
        let (tex, texels) = test_texture(&gl);
        // XYZRHW | DIFFUSE | TEX1 at Direct3D's pixel edges (-0.5), white diffuse as D3DCOLOR.
        let vk = ffp::VsKey {
            rhw: true,
            diffuse: true,
            color_bgra: 1,
            tex_sets: 1,
            tex_dims: [2; 8],
            texgen: [0, 1, 2, 3, 4, 5, 6, 7],
            ..Default::default()
        };
        let mut pk = ffp::PsKey::default();
        pk.count = 1;
        pk.stages[0] = ffp::Stage {
            cop: ffp::top::MODULATE,
            carg: [0, ffp::ta::TEXTURE, ffp::ta::DIFFUSE],
            aop: ffp::top::SELECTARG1,
            aarg: [0, ffp::ta::TEXTURE, 0],
            ..Default::default()
        };
        let p = link(&gl, &ffp::vertex(&vk), &ffp::fragment(&pk), &ffp_attribs()).unwrap();
        let mut verts = Vec::new();
        for (x, y, u, v) in [
            (-0.5, -0.5, 0.0, 0.0),
            (7.5, -0.5, 1.0, 0.0),
            (-0.5, 7.5, 0.0, 1.0),
            (7.5, 7.5, 1.0, 1.0),
        ] {
            verts.extend(f32s(&[x, y, 0.5, 1.0]));
            // B, G, R, A of a color whose red is 0x80 (checks the swizzle: modulated red halves).
            verts.extend([0xff, 0xff, 0x80, 0xff]);
            verts.extend(f32s(&[u, v]));
        }
        let attribs = [
            (ffp::attr::POSITION, 4, glow::FLOAT, false, 0),
            (ffp::attr::DIFFUSE, 4, glow::UNSIGNED_BYTE, true, 16),
            (ffp::attr::TEXCOORD0, 2, glow::FLOAT, false, 20),
        ];
        let out = draw_quad(&gl, p, &verts, &attribs, 28, tex);
        for i in 0..64 {
            let (o, t) = (&out[i * 4..i * 4 + 4], &texels[i * 4..i * 4 + 4]);
            let red = (t[0] as u32 * 0x80 + 127) / 255;
            assert!(
                (o[0] as i32 - red as i32).abs() <= 1,
                "texel {i}: {o:?} vs {t:?}"
            );
            assert_eq!(&o[1..], &t[1..], "texel {i}");
        }
    }
}

#[test]
fn translated_quad_is_pixel_exact() {
    let Some(gl) = context() else { return };
    unsafe {
        let (tex, texels) = test_texture(&gl);
        // vs_1_1: dcl_position v0; dcl_texcoord v1; mov oPos, v0; mov oT0, v1.
        let vs = [
            vs(1, 1),
            ins(op::DCL),
            dcl(usage::POSITION as u32, 0),
            dst(reg::INPUT, 0, 0xf),
            ins(op::DCL),
            dcl(usage::TEXCOORD as u32, 0),
            dst(reg::INPUT, 1, 0xf),
            ins(op::MOV),
            dst(reg::RASTOUT, 0, 0xf),
            src(reg::INPUT, 0, "xyzw", 0),
            ins(op::MOV),
            dst(reg::TEXCRDOUT, 0, 0xf),
            src(reg::INPUT, 1, "xyzw", 0),
            END,
        ];
        // ps_1_1: tex t0; mov r0, t0 (through a bias round trip: (t0 - 0.5) * 2 halved, + 0.5).
        let ps = [
            ps(1, 1),
            ins(op::TEX),
            dst(reg::TEXTURE, 0, 0xf),
            ins(op::MOV),
            dst(reg::TEMP, 0, 0xf),
            src(reg::TEXTURE, 0, "xyzw", 0),
            END,
        ];
        let tvs = glsl::vertex(&shader::parse(&vs).unwrap(), glsl::VsKey::default()).unwrap();
        let tps = glsl::pixel(&shader::parse(&ps).unwrap(), glsl::PsKey::default()).unwrap();
        let p = link(&gl, &tvs.glsl, &tps.glsl, &[("vs_in0", 0), ("vs_in1", 1)]).unwrap();
        // Clip-space quad shifted half a pixel up-left, as Direct3D 9 needs for 1:1 texel mapping.
        let (dx, dy) = (1.0 / 8.0, 1.0 / 8.0);
        let mut verts = Vec::new();
        for (x, y, u, v) in [
            (-1.0, 1.0, 0.0, 0.0),
            (1.0, 1.0, 1.0, 0.0),
            (-1.0, -1.0, 0.0, 1.0),
            (1.0, -1.0, 1.0, 1.0),
        ] {
            verts.extend(f32s(&[x - dx, y + dy, 0.5, 1.0, u, v]));
        }
        let out = draw_quad(
            &gl,
            p,
            &verts,
            &[
                (0, 4, glow::FLOAT, false, 0),
                (1, 2, glow::FLOAT, false, 16),
            ],
            24,
            tex,
        );
        assert_eq!(out, texels);
        let _ = srcmod::NONE;
    }
}

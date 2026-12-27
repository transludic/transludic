//! The GL backend: GLES 3.0 natively, through glow, and WebGL2 in the browser, recorded for
//! the page to run (remote.rs, whose methods are glow's). The front end (super) hands it
//! triangle batches with the fixed-function state that GLES lacks (matrices, texturing on/off,
//! alpha test) and passes the rest of the GL state straight on.

#[cfg(target_family = "wasm")]
pub use super::remote::Gl;
#[cfg(target_family = "wasm")]
use super::remote::{
    Buffer, Framebuffer, Program, Renderbuffer, Texture, UniformLocation, VertexArray,
};
#[cfg(not(target_family = "wasm"))]
pub use glow::Context as Gl;
#[cfg(not(target_family = "wasm"))]
use glow::{
    Buffer, Framebuffer, HasContext, Program, Renderbuffer, Texture, UniformLocation, VertexArray,
};
use std::collections::HashMap;

mod zs;

/// A share group's textures: guest name -> GL texture and the highest mip level uploaded.
pub(super) type Textures = super::contexts::Shared<HashMap<u32, (Texture, i32)>>;

/// Position (x, y, z, w), texture coordinates, color.
pub type Vertex = [f32; 10];

/// User clip plane uniforms (GL 1.1 spec 2.11), passed only when at least one plane is enabled.
#[derive(Clone, Copy, PartialEq)]
pub struct ClipDraw {
    pub mv: [f32; 16],
    pub mask: i32,
    /// User clip planes 0..3 (columns 0..3) and 4..5 (columns 0..1) in eye coordinates, packed
    /// as mat4s so the WebGL2 remote bridge needs no new uniform call.
    pub clip0: [f32; 16],
    pub clip1: [f32; 16],
}

/// Per-batch state that the shader implements.
pub struct Draw {
    pub mvp: [f32; 16],
    pub texture: Option<u32>,
    /// The texture environment with the bound texture's base internal format, as the shader's
    /// u_textured numbers them (FRAGMENT): the mode (1 GL_MODULATE, 2 GL_REPLACE, 3 GL_DECAL,
    /// 4 GL_BLEND, 5 GL_ADD) or'd with 8 times the base (0 RGBA, 1 RGB, 2 ALPHA, 3 LUMINANCE,
    /// 4 LUMINANCE_ALPHA, 5 INTENSITY).
    pub env: i32,
    /// GL alpha test function (GL_LESS...), or 0 for no test.
    pub alpha_func: u32,
    pub alpha_ref: f32,
    /// Fog (GL 1.1 spec 3.9), packed for one uniform: column 0 the modelview's z row (eye z of
    /// a position), column 1 (mode: 0 off, 1 LINEAR, 2 EXP, 3 EXP2; end; 1 / (end - start);
    /// density), column 2 the fog colour; column 3 is the texture environment color
    /// (GL_TEXTURE_ENV_COLOR). A mat4, so the page (remote.rs) needs no new call.
    pub fog: [f32; 16],
    /// Present only when at least one GL_CLIP_PLANE0..5 is enabled (selects the clip shader).
    pub clip: Option<ClipDraw>,
}

const VERTEX: &str = "#version 300 es
uniform mat4 u_mvp;
uniform mat4 u_fog;
in vec4 a_pos;
in vec2 a_uv;
in vec4 a_color;
out vec2 v_uv;
out vec4 v_color;
out float v_fogc;
void main() {
    gl_Position = u_mvp * a_pos;
    v_uv = a_uv;
    v_color = a_color;
    // The fog coordinate: eye-space z, interpolated signed and made |z_eye| per fragment
    // (Mesa: ffvertex_prog.c build_fog, EYE_PLANE_ABSOLUTE): abs per vertex over-fogs a
    // primitive that straddles the eye plane (piglit gl-1.0-fog-linear-floor, Mesa #15407).
    v_fogc = dot(u_fog[0], a_pos);
}";

const VERTEX_CLIP: &str = "#version 300 es
uniform mat4 u_mvp;
uniform mat4 u_fog;
uniform mat4 u_mv;
in vec4 a_pos;
in vec2 a_uv;
in vec4 a_color;
out vec2 v_uv;
out vec4 v_color;
out float v_fogc;
out vec4 v_eye;
void main() {
    gl_Position = u_mvp * a_pos;
    v_uv = a_uv;
    v_color = a_color;
    v_fogc = dot(u_fog[0], a_pos);
    v_eye = u_mv * a_pos;
}";

const FRAGMENT_BODY: &str = "    vec4 c = v_color;
    if (u_textured != 0) {
        // GL 1.1 spec 3.8.5, table 3.11 (GL_ADD: GL 1.3 table 3.23). GLES samples the
        // texture as uploaded; first make it the base internal format's (Ct, At, Lt, It).
        vec4 t = texture(u_tex, v_uv);
        int mode = u_textured & 7, base = u_textured >> 3;
        if (base == 1) t.a = 1.0;
        else if (base == 3) t = vec4(t.rrr, 1.0);
        else if (base == 4) t.rgb = t.rrr;
        else if (base == 5) t = t.rrrr;
        vec4 cc = u_fog[3], r = c;
        if (mode == 1) r = c * t;
        else if (mode == 2) { r.rgb = t.rgb; if (base != 1 && base != 3) r.a = t.a; }
        else if (mode == 3) r.rgb = mix(c.rgb, t.rgb, t.a);
        else if (mode == 4) {
            r.rgb = mix(c.rgb, cc.rgb, t.rgb);
            r.a = base == 5 ? mix(c.a, cc.a, t.a) : c.a * t.a;
        } else if (mode == 5) {
            r.rgb = c.rgb + t.rgb;
            r.a = base == 5 ? c.a + t.a : c.a * t.a;
        }
        if (base == 2) r.rgb = c.rgb; // GL_ALPHA: Cv = Cf in every mode
        c = clamp(r, 0.0, 1.0);
    }
    // Fog blends the colour, not alpha, before the alpha test (GL 1.1 spec 3.9, 4.1).
    int fog_mode = int(u_fog[1].x);
    if (fog_mode != 0) {
        float z = abs(v_fogc), f = 1.0;
        if (fog_mode == 1) f = (u_fog[1].y - z) * u_fog[1].z;
        else if (fog_mode == 2) f = exp(-u_fog[1].w * z);
        else f = exp(-(u_fog[1].w * z) * (u_fog[1].w * z));
        c.rgb = mix(u_fog[2].rgb, c.rgb, clamp(f, 0.0, 1.0));
    }
    float a = c.a, r = u_alpha_ref;
    bool pass = true;
    switch (u_alpha_func) {
        case 0x200: pass = false; break;
        case 0x201: pass = a < r; break;
        case 0x202: pass = a == r; break;
        case 0x203: pass = a <= r; break;
        case 0x204: pass = a > r; break;
        case 0x205: pass = a != r; break;
        case 0x206: pass = a >= r; break;
    }
    if (!pass) discard;
    o_color = c;
}";

const FRAGMENT_HEAD: &str = "#version 300 es
precision highp float;
uniform sampler2D u_tex;
// 0: untextured; else Draw::env.
uniform int u_textured;
uniform int u_alpha_func;
uniform float u_alpha_ref;
uniform mat4 u_fog;
in vec2 v_uv;
in vec4 v_color;
in float v_fogc;
out vec4 o_color;
void main() {\n";

const FRAGMENT_CLIP_HEAD: &str = "#version 300 es
precision highp float;
uniform sampler2D u_tex;
uniform int u_textured;
uniform int u_alpha_func;
uniform float u_alpha_ref;
uniform mat4 u_fog;
uniform int u_clip_mask;
uniform mat4 u_clip0;
uniform mat4 u_clip1;
in vec2 v_uv;
in vec4 v_color;
in float v_fogc;
in vec4 v_eye;
out vec4 o_color;
void main() {
    if ((u_clip_mask & 1) != 0 && dot(v_eye, u_clip0[0]) < 0.0) discard;
    if ((u_clip_mask & 2) != 0 && dot(v_eye, u_clip0[1]) < 0.0) discard;
    if ((u_clip_mask & 4) != 0 && dot(v_eye, u_clip0[2]) < 0.0) discard;
    if ((u_clip_mask & 8) != 0 && dot(v_eye, u_clip0[3]) < 0.0) discard;
    if ((u_clip_mask & 16) != 0 && dot(v_eye, u_clip1[0]) < 0.0) discard;
    if ((u_clip_mask & 32) != 0 && dot(v_eye, u_clip1[1]) < 0.0) discard;
";

struct ClipProgram {
    program: Program,
    u_mvp: Option<UniformLocation>,
    u_textured: Option<UniformLocation>,
    u_alpha_func: Option<UniformLocation>,
    u_alpha_ref: Option<UniformLocation>,
    u_fog: Option<UniformLocation>,
    u_mv: Option<UniformLocation>,
    u_clip_mask: Option<UniformLocation>,
    u_clip0: Option<UniformLocation>,
    u_clip1: Option<UniformLocation>,
}

pub struct Renderer {
    pub gl: Gl,
    u_mvp: Option<UniformLocation>,
    u_textured: Option<UniformLocation>,
    u_alpha_func: Option<UniformLocation>,
    u_alpha_ref: Option<UniformLocation>,
    u_fog: Option<UniformLocation>,
    /// Guest texture name -> GL texture, and the highest mip level uploaded.
    textures: Textures,
    /// The program's size: its window's, which its viewports and scissor boxes are in.
    pub width: u32,
    pub height: u32,
    /// Frames are drawn at `scale` times the program's size (see `scale_for`), as emulators
    /// render at a higher internal resolution: the program's viewports and scissor boxes are
    /// multiplied by it, and the projection maps what it draws to them, so the same calls draw
    /// sharper on a high-DPI screen.
    scale: u32,
    /// Whether the scissor test is on: it would clip copies between framebuffers.
    scissor: bool,
    /// What the last draw set (None: unknown), so a draw only sends what changed: in the
    /// browser each GL call is a call out to JavaScript.
    last: Option<Draw>,
    /// The u_textured value last sent.
    textured: Option<i32>,
    /// The texture bound now.
    bound: Option<Texture>,
    /// The plain program (no clip uniforms/varying/tests) and the clip program (compiled on
    /// first use when a user clip plane is enabled).
    program: Program,
    clip_program: Option<ClipProgram>,
    clip_program_failed: bool,
    using_clip: bool,
    vao: VertexArray,
    vbo: Buffer,
    /// Whether the core profile (opengl32_core) drew through this GLES context since the GL 1.x
    /// front last set its bindings (`lend`, `reclaim`).
    lent: bool,
    /// glDrawPixels' image (`draw_pixels`), made on first use; never a guest texture name.
    pixels: Option<Texture>,
    /// The color and depth/stencil storage (format, buffer) of the offscreen framebuffer frames
    /// are drawn into (`fbo`), of the window's size times `scale`. Natively frames are read back
    /// from it; in the browser the page copies each finished one to its canvas, so the canvas
    /// shows only whole frames (one may reach the page in parts, see remote.rs) and, as
    /// natively, what is drawn stays until drawn over.
    storage: Vec<(u32, Renderbuffer)>,
    fbo: Framebuffer,
    /// At a scale above 1: a framebuffer of the program's size and its color storage, made
    /// when first needed, which frames are downsampled into to be read back (`bind_read`).
    small: Option<(Framebuffer, Renderbuffer)>,
    /// The front colour buffer (glDrawBuffer/glReadBuffer GL_FRONT, issue 1339): a framebuffer
    /// with colour storage of its own and the back buffer's depth/stencil (the window has one),
    /// made when a program first selects GL_FRONT. `fbo` is the back buffer. Until then
    /// SwapBuffers copies nothing and frames are shown from `fbo`; once made, SwapBuffers
    /// copies the back buffer into it (`swap`) and frames are shown from it.
    front: Option<(Framebuffer, Renderbuffer)>,
    /// The buffers glDrawBuffer and glReadBuffer select (`set_buffers`).
    draw: ColorBuffer,
    read: ColorBuffer,
    /// The program glReadPixels of depth and stencil draws with (zs.rs), made on first use.
    zs_program: Option<zs::ZsProgram>,
    #[cfg(not(target_family = "wasm"))]
    readback: Readback,
}

/// A window colour buffer that draws or reads go to (GL 1.1 spec 4.2.1, 4.3.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ColorBuffer {
    Back,
    Front,
    /// GL_NONE: colour writes are discarded (no read comes here: the front end refuses them).
    None,
}

/// What `Renderer::read_frame_late` gave: the frame presented before this one.
#[cfg(not(target_family = "wasm"))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Late {
    /// None: this is the first frame.
    First,
    /// Presented at this size but not read back: nothing wanted its pixels.
    Unread(u32, u32),
    /// Read back, at this size.
    Read(u32, u32),
}

/// Natively, frames are read back a frame late (see Renderer::read_frame_late).
#[cfg(not(target_family = "wasm"))]
struct Readback {
    /// The pixel buffer each frame is copied into, and its size in bytes.
    pbo: Buffer,
    size: usize,
    /// The size of the frame in `pbo`, if its copy was started.
    pending: Option<(u32, u32)>,
    /// The size of the frame presented last, read back or not (None before the first).
    last: Option<(u32, u32)>,
    /// Tests: the copies into `pbo` started.
    #[cfg(test)]
    copies: u32,
    /// THESEUS_READBACK=sync: read each frame back at once instead (waiting for the GPU to
    /// finish it).
    sync: bool,
}

/// The factor frames are drawn at, for a program of this size, from THESEUS_GL_SCALE: a whole
/// number, or `<W>x<H>`, the device pixels the frame is shown on (the page's ?res=native), for
/// the largest factor that fits. Whole factors keep every program pixel the same number of
/// pixels (text drawn with GL_NEAREST stays even); at most 4, which is 16 times the pixels to
/// fill.
fn scale_for(width: u32, height: u32) -> u32 {
    const MAX: u32 = 4;
    let Some(v) = host::env_var("THESEUS_GL_SCALE") else {
        return 1;
    };
    let k = match v.split_once('x') {
        // (A display smaller than the program's size: 1.)
        Some((w, h)) => match (w.parse::<u32>(), h.parse::<u32>()) {
            (Ok(w), Ok(h)) => Some((w / width.max(1)).min(h / height.max(1)).max(1)),
            _ => None,
        },
        None => v.parse().ok().filter(|&k| k > 0),
    };
    let Some(k) = k else {
        log::warn!("THESEUS_GL_SCALE={v}: drawing at 1x");
        return 1;
    };
    k.min(MAX)
}

/// New storage of this format and size for an attachment of the bound framebuffer.
unsafe fn attach(
    gl: &Gl,
    attachment: u32,
    format: u32,
    width: u32,
    height: u32,
) -> Result<Renderbuffer, String> {
    unsafe {
        let rb = gl.create_renderbuffer()?;
        size(gl, rb, format, width, height);
        gl.framebuffer_renderbuffer(glow::FRAMEBUFFER, attachment, glow::RENDERBUFFER, Some(rb));
        Ok(rb)
    }
}

unsafe fn size(gl: &Gl, rb: Renderbuffer, format: u32, width: u32, height: u32) {
    unsafe {
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(rb));
        gl.renderbuffer_storage(glow::RENDERBUFFER, format, width as i32, height as i32);
    }
}

unsafe fn link_program(gl: &Gl, vs: &str, fs: &str) -> Result<Program, String> {
    unsafe {
        let program = gl.create_program()?;
        for (kind, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
            let s = gl.create_shader(kind)?;
            gl.shader_source(s, src);
            gl.compile_shader(s);
            if !gl.get_shader_compile_status(s) {
                return Err(gl.get_shader_info_log(s));
            }
            gl.attach_shader(program, s);
        }
        for (i, name) in ["a_pos", "a_uv", "a_color"].iter().enumerate() {
            gl.bind_attrib_location(program, i as u32, name);
        }
        gl.link_program(program);
        if !gl.get_program_link_status(program) {
            return Err(gl.get_program_info_log(program));
        }
        Ok(program)
    }
}

impl Renderer {
    /// Set up the shader and buffers, and an offscreen framebuffer of the window's size times
    /// the scale.
    pub fn new(gl: Gl, width: u32, height: u32) -> Result<Self, String> {
        unsafe {
            let frag = format!("{FRAGMENT_HEAD}{FRAGMENT_BODY}");
            let program = link_program(&gl, VERTEX, &frag)?;
            gl.use_program(Some(program));
            let vao = gl.create_vertex_array()?;
            gl.bind_vertex_array(Some(vao));
            let vbo = gl.create_buffer()?;
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(vbo));
            let stride = std::mem::size_of::<Vertex>() as i32;
            for (i, (size, offset)) in [(4, 0), (2, 16), (4, 24)].into_iter().enumerate() {
                gl.enable_vertex_attrib_array(i as u32);
                gl.vertex_attrib_pointer_f32(i as u32, size, glow::FLOAT, false, stride, offset);
            }
            let scale = scale_for(width, height);
            let (w, h) = (width * scale, height * scale);
            let mut storage = Vec::new();
            let fbo = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fbo));
            for (format, attachment) in [
                (glow::RGBA8, glow::COLOR_ATTACHMENT0),
                (glow::DEPTH24_STENCIL8, glow::DEPTH_STENCIL_ATTACHMENT),
            ] {
                storage.push((format, attach(&gl, attachment, format, w, h)?));
            }
            gl.viewport(0, 0, w as i32, h as i32);
            // The initial scissor box is the window (GL 1.1 spec 4.1.2); GLES's is the size of
            // the surface the context was made with (none here, or the canvas before
            // resize_canvas), not this framebuffer's (issue 1328).
            gl.scissor(0, 0, w as i32, h as i32);
            #[cfg(target_family = "wasm")]
            gl.resize_canvas(w, h, scale);
            #[cfg(not(target_family = "wasm"))]
            let readback = Readback {
                pbo: gl.create_buffer()?,
                size: 0,
                pending: None,
                last: None,
                #[cfg(test)]
                copies: 0,
                sync: host::env_var("THESEUS_READBACK").as_deref() == Some("sync"),
            };
            Ok(Renderer {
                u_mvp: gl.get_uniform_location(program, "u_mvp"),
                u_textured: gl.get_uniform_location(program, "u_textured"),
                u_alpha_func: gl.get_uniform_location(program, "u_alpha_func"),
                u_alpha_ref: gl.get_uniform_location(program, "u_alpha_ref"),
                u_fog: gl.get_uniform_location(program, "u_fog"),
                gl,
                textures: Textures::default(),
                width,
                height,
                scale,
                scissor: false,
                last: None,
                textured: None,
                bound: None,
                program,
                clip_program: None,
                clip_program_failed: false,
                using_clip: false,
                vao,
                vbo,
                lent: false,
                pixels: None,
                storage,
                fbo,
                small: None,
                front: None,
                draw: ColorBuffer::Back,
                read: ColorBuffer::Back,
                zs_program: None,
                #[cfg(not(target_family = "wasm"))]
                readback,
            })
        }
    }

    pub fn draw(&mut self, d: &Draw, vertices: &[Vertex]) {
        let tex = d
            .texture
            .and_then(|t| self.textures.lock().get(&t).map(|t| t.0));
        self.draw_with(d, tex, vertices);
    }

    fn ensure_clip_program(&mut self) -> bool {
        if self.clip_program.is_some() {
            return true;
        }
        if self.clip_program_failed {
            return false;
        }
        let frag = format!("{FRAGMENT_CLIP_HEAD}{FRAGMENT_BODY}");
        match unsafe { link_program(&self.gl, VERTEX_CLIP, &frag) } {
            Ok(program) => {
                let gl = &self.gl;
                self.clip_program = Some(ClipProgram {
                    u_mvp: unsafe { gl.get_uniform_location(program, "u_mvp") },
                    u_textured: unsafe { gl.get_uniform_location(program, "u_textured") },
                    u_alpha_func: unsafe { gl.get_uniform_location(program, "u_alpha_func") },
                    u_alpha_ref: unsafe { gl.get_uniform_location(program, "u_alpha_ref") },
                    u_fog: unsafe { gl.get_uniform_location(program, "u_fog") },
                    u_mv: unsafe { gl.get_uniform_location(program, "u_mv") },
                    u_clip_mask: unsafe { gl.get_uniform_location(program, "u_clip_mask") },
                    u_clip0: unsafe { gl.get_uniform_location(program, "u_clip0") },
                    u_clip1: unsafe { gl.get_uniform_location(program, "u_clip1") },
                    program,
                });
                true
            }
            Err(e) => {
                self.clip_program_failed = true;
                log::error!("OpenGL: clip shader failed: {e}");
                false
            }
        }
    }

    /// `draw` with the GL texture `tex` (None: untextured).
    fn draw_with(&mut self, d: &Draw, tex: Option<Texture>, vertices: &[Vertex]) {
        let want_clip = d.clip.is_some() && self.ensure_clip_program();
        let gl = &self.gl;
        unsafe {
            if want_clip != self.using_clip {
                let prog = if want_clip {
                    self.clip_program.as_ref().map(|c| c.program)
                } else {
                    Some(self.program)
                };
                gl.use_program(prog);
                self.using_clip = want_clip;
                self.last = None;
                self.textured = None;
            }
            let (u_mvp, u_textured, u_alpha_func, u_alpha_ref, u_fog) = if want_clip {
                let Some(cp) = self.clip_program.as_ref() else {
                    return;
                };
                (
                    cp.u_mvp.as_ref(),
                    cp.u_textured.as_ref(),
                    cp.u_alpha_func.as_ref(),
                    cp.u_alpha_ref.as_ref(),
                    cp.u_fog.as_ref(),
                )
            } else {
                (
                    self.u_mvp.as_ref(),
                    self.u_textured.as_ref(),
                    self.u_alpha_func.as_ref(),
                    self.u_alpha_ref.as_ref(),
                    self.u_fog.as_ref(),
                )
            };
            let last = self.last.as_ref();
            if last.is_none_or(|l| l.mvp != d.mvp) {
                gl.uniform_matrix_4_f32_slice(u_mvp, false, &d.mvp);
            }
            let textured = if tex.is_some() { d.env } else { 0 };
            if self.textured != Some(textured) {
                gl.uniform_1_i32(u_textured, textured);
                self.textured = Some(textured);
            }
            if self.bound != tex || last.is_none() {
                gl.bind_texture(glow::TEXTURE_2D, tex);
                self.bound = tex;
            }
            if last.is_none_or(|l| l.alpha_func != d.alpha_func) {
                gl.uniform_1_i32(u_alpha_func, d.alpha_func as i32);
            }
            if last.is_none_or(|l| l.alpha_ref != d.alpha_ref) {
                gl.uniform_1_f32(u_alpha_ref, d.alpha_ref);
            }
            if last.is_none_or(|l| l.fog != d.fog) {
                gl.uniform_matrix_4_f32_slice(u_fog, false, &d.fog);
            }
            if want_clip && let (Some(c), Some(cp)) = (d.clip, self.clip_program.as_ref()) {
                let lc = last.and_then(|l| l.clip);
                if lc.is_none_or(|l| l.mask != c.mask) {
                    gl.uniform_1_i32(cp.u_clip_mask.as_ref(), c.mask);
                }
                if lc.is_none_or(|l| l.mv != c.mv) {
                    gl.uniform_matrix_4_f32_slice(cp.u_mv.as_ref(), false, &c.mv);
                }
                if lc.is_none_or(|l| l.clip0 != c.clip0) {
                    gl.uniform_matrix_4_f32_slice(cp.u_clip0.as_ref(), false, &c.clip0);
                }
                if lc.is_none_or(|l| l.clip1 != c.clip1) {
                    gl.uniform_matrix_4_f32_slice(cp.u_clip1.as_ref(), false, &c.clip1);
                }
            }
            self.last = Some(Draw {
                mvp: d.mvp,
                texture: d.texture,
                env: d.env,
                alpha_func: d.alpha_func,
                alpha_ref: d.alpha_ref,
                fog: d.fog,
                clip: d.clip,
            });
            let bytes = std::slice::from_raw_parts(
                vertices.as_ptr() as *const u8,
                std::mem::size_of_val(vertices),
            );
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes, glow::STREAM_DRAW);
            gl.draw_arrays(glow::TRIANGLES, 0, vertices.len() as i32);
        }
    }

    /// glDrawPixels' fragments (GL 1.1 spec 3.6.4): the width x height RGBA8 image `rgba`
    /// (bottom row first) drawn as a rectangle from window position (x0, y0) to (x1, y1) (the
    /// raster position and that plus the zoomed size; x1 < x0 or y1 < y0 mirrors it), at window
    /// depth `z` in [0, 1] (`depth_range`: GLES's glDepthRange, low and high), through the
    /// per-fragment operations as set (scissor, alpha test, stencil, depth, blending). The
    /// colour is the image's (GL_REPLACE), never textured or fogged. The viewport is the
    /// window's during the draw; the caller sets its own again. Mesa: state_tracker
    /// st_cb_drawpixels.c draws a textured quad the same way.
    #[allow(clippy::too_many_arguments)]
    pub fn draw_pixels(
        &mut self,
        rgba: &[u8],
        w: i32,
        h: i32,
        [x0, y0, x1, y1]: [f32; 4],
        z: f32,
        depth_range: [f32; 2],
        alpha: (u32, f32),
    ) {
        let (fw, fh) = (self.width.max(1) as f32, self.height.max(1) as f32);
        let ndc = |v: f32, size: f32| v * 2.0 / size - 1.0;
        let [lo, hi] = depth_range;
        // GLES maps clip z in [-1, 1] to [lo, hi]: the z that lands on `z`.
        let zc = if hi > lo {
            ((z - lo) * 2.0 / (hi - lo) - 1.0).clamp(-1.0, 1.0)
        } else {
            0.0
        };
        let (ax, ay, bx, by) = (ndc(x0, fw), ndc(y0, fh), ndc(x1, fw), ndc(y1, fh));
        let v = |x: f32, y: f32, u: f32, t: f32| -> Vertex { [x, y, zc, 1., u, t, 1., 1., 1., 1.] };
        let quad = [
            v(ax, ay, 0., 0.),
            v(bx, ay, 1., 0.),
            v(bx, by, 1., 1.),
            v(ax, ay, 0., 0.),
            v(bx, by, 1., 1.),
            v(ax, by, 0., 1.),
        ];
        let gl = &self.gl;
        let tex = unsafe {
            let t = match self.pixels {
                Some(t) => t,
                None => {
                    let Ok(t) = gl.create_texture() else { return };
                    gl.bind_texture(glow::TEXTURE_2D, Some(t));
                    for (p, v) in [
                        (glow::TEXTURE_MIN_FILTER, glow::NEAREST),
                        (glow::TEXTURE_MAG_FILTER, glow::NEAREST),
                        (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
                        (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
                    ] {
                        gl.tex_parameter_i32(glow::TEXTURE_2D, p, v as i32);
                    }
                    self.pixels = Some(t);
                    t
                }
            };
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 1);
            gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                w,
                h,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(rgba)),
            );
            let k = self.scale as i32;
            gl.viewport(
                0,
                0,
                (self.width as i32).saturating_mul(k),
                (self.height as i32).saturating_mul(k),
            );
            t
        };
        // Forget what the last draw set: this one changes the matrix, texture and environment.
        self.last = None;
        self.textured = None;
        self.bound = None;
        let mut mvp = [0.; 16];
        for i in [0, 5, 10, 15] {
            if let Some(m) = mvp.get_mut(i) {
                *m = 1.;
            }
        }
        let d = Draw {
            mvp,
            texture: None,
            env: 2, // GL_REPLACE on an RGBA image (Draw::env)
            alpha_func: alpha.0,
            alpha_ref: alpha.1,
            fog: [0.; 16],
            clip: None,
        };
        self.draw_with(&d, Some(tex), &quad);
        self.last = None;
        self.textured = None;
        self.bound = None;
    }

    /// The GL texture for a guest texture name, created on first use and left bound.
    fn bind(&mut self, name: u32) -> Texture {
        let gl = &self.gl;
        let mut textures = self.textures.lock();
        let t = textures.entry(name).or_insert_with(|| unsafe {
            let t = gl.create_texture().unwrap();
            gl.bind_texture(glow::TEXTURE_2D, Some(t));
            // GL 1.x defaults that GLES doesn't share.
            gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, 0);
            (t, 0)
        });
        let t = t.0;
        unsafe { gl.bind_texture(glow::TEXTURE_2D, Some(t)) };
        self.bound = Some(t);
        t
    }

    /// glTexImage2D/glTexSubImage2D: `format` is GL_RGBA, GL_RGB, GL_LUMINANCE or GL_ALPHA with
    /// GL_UNSIGNED_BYTE data; `offset` is None for a whole level.
    pub fn upload(
        &mut self,
        name: u32,
        level: i32,
        offset: Option<(i32, i32)>,
        w: i32,
        h: i32,
        format: u32,
        align: u32,
        data: Option<&[u8]>,
    ) {
        self.bind(name);
        let gl = &self.gl;
        unsafe {
            gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, align as i32);
            let pixels = glow::PixelUnpackData::Slice(data);
            match offset {
                None => {
                    gl.tex_image_2d(
                        glow::TEXTURE_2D,
                        level,
                        format as i32,
                        w,
                        h,
                        0,
                        format,
                        glow::UNSIGNED_BYTE,
                        pixels,
                    );
                    let mut textures = self.textures.lock();
                    let Some(t) = textures.get_mut(&name) else {
                        return;
                    };
                    if level > t.1 {
                        t.1 = level;
                        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_MAX_LEVEL, level);
                    }
                }
                Some((x, y)) => gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    level,
                    x,
                    y,
                    w,
                    h,
                    format,
                    glow::UNSIGNED_BYTE,
                    pixels,
                ),
            }
        }
    }

    pub fn tex_parameter(&mut self, name: u32, pname: u32, value: i32) {
        const GL_CLAMP: i32 = 0x2900; // not in GLES
        let value = if value == GL_CLAMP {
            glow::CLAMP_TO_EDGE as i32
        } else {
            value
        };
        self.bind(name);
        unsafe { self.gl.tex_parameter_i32(glow::TEXTURE_2D, pname, value) };
    }

    /// Exchange the current share group's textures with `t` (contexts.rs): what is bound and
    /// what the last draw set are forgotten, so the next draw sets them again.
    pub(super) fn swap_textures(&mut self, t: &mut Textures) {
        std::mem::swap(&mut self.textures, t);
        self.bound = None;
        self.last = None;
        unsafe { self.gl.bind_texture(glow::TEXTURE_2D, None) };
    }

    /// Delete a share group's textures (its last context was deleted).
    pub(super) fn delete_textures(&mut self, t: Textures) {
        for (tex, _) in std::mem::take(&mut *t.lock()).into_values() {
            unsafe { self.gl.delete_texture(tex) };
            if self.bound == Some(tex) {
                self.bound = None;
            }
        }
        self.last = None;
    }

    pub fn delete_texture(&mut self, name: u32) {
        if let Some((t, _)) = self.textures.lock().remove(&name) {
            unsafe { self.gl.delete_texture(t) };
            if self.bound == Some(t) {
                self.bound = None;
            }
            self.last = None;
        }
    }

    /// Follow a change of the window's size (the program changed resolution): resize what
    /// is drawn into; true if it changed. The program's viewport and scissor box stay as it
    /// set them (front.rs follow_window_size gives them the new scale).
    pub fn resize(&mut self, width: u32, height: u32) -> bool {
        if (width, height) == (self.width, self.height) || width == 0 || height == 0 {
            return false;
        }
        let scale = scale_for(width, height);
        log::info!(
            "OpenGL: {}x{} -> {width}x{height}, drawn at {scale}x",
            self.width,
            self.height
        );
        let (w, h) = (width * scale, height * scale);
        unsafe {
            for &(format, rb) in &self.storage {
                size(&self.gl, rb, format, w, h);
            }
            if let Some((_, rb)) = self.small {
                size(&self.gl, rb, glow::RGBA8, width, height);
            }
            if let Some((_, rb)) = self.front {
                size(&self.gl, rb, glow::RGBA8, w, h);
            }
        }
        #[cfg(target_family = "wasm")]
        self.gl.resize_canvas(w, h, scale);
        (self.width, self.height, self.scale) = (width, height, scale);
        true
    }

    /// The core profile (opengl32_core) is made current: it draws through this GLES context
    /// with its own programs, vertex arrays, buffers, texture units, samplers and framebuffers.
    /// The program's glDrawBuffer(GL_NONE) is per-framebuffer GLES state on `fbo`, which is
    /// also the core profile's framebuffer 0: put it back to colour attachment 0 (the core
    /// context's own initial GL_BACK, GL 3.3 core 4.2.1), as `reclaim` sets it again for the
    /// front. Only when the context comes from the GL 1.x front, which is when this returns
    /// true (the caller then sets the core's state again, opengl32_core state.rs `retake`):
    /// lent already (the core made current again, e.g. after wglMakeCurrent(NULL), which
    /// reclaims nothing), the GLES state is the core's own, and its cached bindings must stay
    /// true.
    pub fn lend(&mut self) -> bool {
        if std::mem::replace(&mut self.lent, true) {
            return false;
        }
        unsafe {
            self.gl
                .bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.fbo));
            self.gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
        }
        true
    }

    /// A GL 1.x context is made current: if the core profile drew since `lend`, bind again what
    /// the front's draws assume (`new`) and forget what the last draw set, so the next one sets
    /// it all (issue 0874); true if it did. The front sets the state it mirrors itself
    /// (front.rs apply_gles).
    pub fn reclaim(&mut self) -> bool {
        if !std::mem::take(&mut self.lent) {
            return false;
        }
        let gl = &self.gl;
        unsafe {
            gl.use_program(Some(self.program));
            gl.bind_vertex_array(Some(self.vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.vbo));
            gl.bind_buffer(glow::PIXEL_UNPACK_BUFFER, None);
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            gl.active_texture(glow::TEXTURE0);
            gl.bind_sampler(0, None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
            // The program's draw and read buffers (glDrawBuffer, glReadBuffer).
            self.bind_buffers();
            // GL 1.1 has neither (the front never sets them): their initial values.
            gl.blend_equation_separate(glow::FUNC_ADD, glow::FUNC_ADD);
            gl.blend_color(0., 0., 0., 0.);
            // Capabilities the core profile can enable (opengl32_core GLES_CAPS) that the front
            // never sets: their initial value, off (GL 1.1 has none of them; Mesa keeps each
            // per context and starts them FALSE: main/multisample.c _mesa_init_multisample for
            // the two sample-coverage ones, ctx->RasterDiscard of the zeroed context,
            // main/enable.c _mesa_set_enable).
            // Left on, rasterizer discard drops every GL 1.x draw and clear. The core profile
            // has no glSampleCoverage, so the coverage value is still its initial one.
            gl.disable(glow::RASTERIZER_DISCARD);
            gl.disable(glow::SAMPLE_ALPHA_TO_COVERAGE);
            gl.disable(glow::SAMPLE_COVERAGE);
        }
        self.using_clip = false;
        self.last = None;
        self.textured = None;
        self.bound = None;
        true
    }

    /// The framebuffer frames are drawn into (the core profile's framebuffer 0).
    pub fn frame_fbo(&self) -> Framebuffer {
        self.fbo
    }

    /// The factor frames are drawn at (see `scale_for`).
    pub fn scale(&self) -> u32 {
        self.scale
    }

    /// glViewport, in the program's pixels.
    pub fn viewport(&self, x: i32, y: i32, width: i32, height: i32) {
        let k = self.scale as i32;
        unsafe { self.gl.viewport(x * k, y * k, width * k, height * k) };
    }

    /// glScissor, in the program's pixels.
    pub fn scissor(&self, x: i32, y: i32, width: i32, height: i32) {
        let k = self.scale as i32;
        unsafe { self.gl.scissor(x * k, y * k, width * k, height * k) };
    }

    /// glEnable/glDisable of a capability GLES has.
    pub fn set_cap(&mut self, cap: u32, on: bool) {
        if cap == glow::SCISSOR_TEST {
            self.scissor = on;
        }
        unsafe {
            if on {
                self.gl.enable(cap)
            } else {
                self.gl.disable(cap)
            }
        }
    }

    /// In the browser: the frame is done, and the page shows it.
    #[cfg(target_family = "wasm")]
    pub fn present(&mut self) {
        // A scripted wait for a pixel (THESEUS_INPUT until:/tapuntil:) looks at presented
        // frames. Natively the window's copy of each frame feeds it (user32 window.rs
        // probe_pixel); in the browser no frame comes back, so the wait never ended (issue 2204):
        // the one pixel is read here, while a wait is on (a read waits for the page).
        crate::user32::script::probe_present(|x, y| self.pixel_at(x, y));
        self.present_with(|fb, w, h| self.gl.present(fb, w, h));
    }

    /// The shown frame's color (0xRRGGBB) at the program's pixel (x, y), counted from the top
    /// left as the window's are, read back at once; None outside the frame.
    pub fn pixel_at(&mut self, x: u32, y: u32) -> Option<u32> {
        if x >= self.width || y >= self.height {
            return None;
        }
        // GL's rows go bottom first (GL ES 3.0 4.3.1: ReadPixels' (x, y) is the lower left
        // corner). read_rect_of reads the frame at the program's size (bind_read: at a scale
        // above 1, a copy downsampled to it), so these are the program's pixels, unscaled.
        let gx = x;
        // y < height (checked above), so height - 1 - y can't underflow.
        let gy = self.height.saturating_sub(1).saturating_sub(y);
        let mut px = [0u8; 4];
        self.read_rect_of(
            self.shown(),
            i32::try_from(gx).ok()?,
            i32::try_from(gy).ok()?,
            1,
            1,
            &mut px,
        );
        let [r, g, b, _] = px;
        Some(u32::from(r) << 16 | u32::from(g) << 8 | u32::from(b))
    }

    /// `present` through `show` (the page's Present op, web/webgl.ts case 48, which leaves the
    /// shown framebuffer bound for drawing): then the program's draw and read buffers are bound
    /// again, or the next frame would draw into the front buffer once there is one.
    pub(super) fn present_with(&self, show: impl FnOnce(Framebuffer, u32, u32)) {
        let k = self.scale;
        show(
            self.shown(),
            self.width.saturating_mul(k),
            self.height.saturating_mul(k),
        );
        if !self.lent {
            self.bind_buffers();
        }
    }

    /// Have reads read the frame at the program's size: at a scale above 1, a copy of it
    /// downsampled with linear filtering (an average of 2x2 pixels at scale 2), so the program
    /// gets the pixels it asked for (glReadPixels: Deus Ex's `shot`). `done_reading` goes back
    /// to drawing.
    fn bind_read(&mut self, src: Framebuffer) -> Result<(), String> {
        unsafe { self.gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(src)) };
        if self.scale == 1 {
            return Ok(());
        }
        let gl = &self.gl;
        let (w, h, k) = (self.width as i32, self.height as i32, self.scale as i32);
        unsafe {
            let small = match self.small {
                Some((fb, _)) => fb,
                None => {
                    let fb = gl.create_framebuffer()?;
                    gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
                    let (format, attachment) = (glow::RGBA8, glow::COLOR_ATTACHMENT0);
                    let rb = attach(gl, attachment, format, self.width, self.height)?;
                    gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(src));
                    self.small = Some((fb, rb));
                    fb
                }
            };
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(small));
            if self.scissor {
                gl.disable(glow::SCISSOR_TEST);
            }
            let (mask, filter) = (glow::COLOR_BUFFER_BIT, glow::LINEAR);
            gl.blit_framebuffer(0, 0, w * k, h * k, 0, 0, w, h, mask, filter);
            if self.scissor {
                gl.enable(glow::SCISSOR_TEST);
            }
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(small));
        }
        Ok(())
    }

    fn done_reading(&self) {
        if !self.lent {
            self.bind_buffers();
        } else if self.scale != 1 {
            // The core profile's framebuffer 0 is the back buffer: drawing there again (it
            // binds its own framebuffers afterwards: opengl32_core after_present).
            unsafe { self.gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo)) };
        }
    }

    /// The framebuffer of a colour buffer (GL_NONE: the back buffer's, drawn with no colour
    /// output).
    fn framebuffer(&self, b: ColorBuffer) -> Framebuffer {
        match (b, self.front) {
            (ColorBuffer::Front, Some((fb, _))) => fb,
            _ => self.fbo,
        }
    }

    /// The framebuffer frames are shown from: the front buffer once there is one (see
    /// `front`), and while the core profile has the context (it draws and swaps the back
    /// buffer, its framebuffer 0), the back buffer.
    fn shown(&self) -> Framebuffer {
        match self.front {
            Some((fb, _)) if !self.lent => fb,
            _ => self.fbo,
        }
    }

    /// Bind the program's draw and read buffers: draws, clears and glDrawPixels go to the draw
    /// framebuffer, glReadPixels and glCopyTexImage2D read the read framebuffer.
    fn bind_buffers(&self) {
        let gl = &self.gl;
        let out = match self.draw {
            ColorBuffer::None => glow::NONE,
            _ => glow::COLOR_ATTACHMENT0,
        };
        unsafe {
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(self.framebuffer(self.draw)));
            gl.draw_buffers(&[out]);
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.framebuffer(self.read)));
        }
    }

    /// glDrawBuffer/glReadBuffer (GL 1.1 spec 4.2.1, 4.3.2): the buffers draws go to and reads
    /// come from. The front buffer is made on first use (`front`).
    /// Mesa: main/buffers.c _mesa_drawbuffers, _mesa_readbuffer.
    pub fn set_buffers(&mut self, draw: ColorBuffer, read: ColorBuffer) {
        if (draw, read) == (self.draw, self.read) {
            return;
        }
        let wants_front = draw == ColorBuffer::Front || read == ColorBuffer::Front;
        if wants_front && self.front.is_none() {
            if let Err(e) = self.make_front() {
                log::error!("OpenGL: front buffer: {e}");
            }
        }
        (self.draw, self.read) = (draw, read);
        self.bind_buffers();
    }

    /// Make the front buffer (`front`), holding what the back buffer holds now: until it is
    /// made SwapBuffers keeps no copy, and the frame shown is the back buffer's.
    fn make_front(&mut self) -> Result<(), String> {
        let gl = &self.gl;
        let k = self.scale;
        let (w, h) = (self.width.saturating_mul(k), self.height.saturating_mul(k));
        let depth = self
            .storage
            .iter()
            .find(|&&(f, _)| f == glow::DEPTH24_STENCIL8)
            .map(|&(_, rb)| rb);
        unsafe {
            let fb = gl.create_framebuffer()?;
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(fb));
            let rb = attach(gl, glow::COLOR_ATTACHMENT0, glow::RGBA8, w, h)?;
            gl.framebuffer_renderbuffer(
                glow::FRAMEBUFFER,
                glow::DEPTH_STENCIL_ATTACHMENT,
                glow::RENDERBUFFER,
                depth,
            );
            self.front = Some((fb, rb));
            self.copy_back_to(fb);
        }
        Ok(())
    }

    /// Copy the back buffer's colour into `dst` (unscissored: a blit is clipped only by the
    /// scissor test), then bind the program's buffers again.
    fn copy_back_to(&self, dst: Framebuffer) {
        let gl = &self.gl;
        let k = self.scale as i32;
        let (w, h) = (
            (self.width as i32).saturating_mul(k),
            (self.height as i32).saturating_mul(k),
        );
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.fbo));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(dst));
            if self.scissor {
                gl.disable(glow::SCISSOR_TEST);
            }
            let (mask, filter) = (glow::COLOR_BUFFER_BIT, glow::NEAREST);
            gl.blit_framebuffer(0, 0, w, h, 0, 0, w, h, mask, filter);
            if self.scissor {
                gl.enable(glow::SCISSOR_TEST);
            }
        }
        self.bind_buffers();
    }

    /// SwapBuffers: the back buffer's colour is copied to the front buffer, if there is one,
    /// and the back buffer keeps it (Windows leaves the back buffer undefined after a swap;
    /// piglit gl-1.0/swapbuffers-behavior accepts a copy). While the core profile has the
    /// context nothing is copied: frames are shown from the back buffer (`shown`).
    pub fn swap(&mut self) {
        if let (Some((fb, _)), false) = (self.front, self.lent) {
            self.copy_back_to(fb);
        }
    }

    /// Natively, the previous frame as RGBA rows, bottom row first, and its size. A frame read
    /// back at once makes the CPU wait until the GPU has drawn it, so the two never work at the
    /// same time: instead this frame's copy into a pixel buffer starts here, and is collected
    /// at the next call, long after the GPU finished it (one frame of latency). Only a frame
    /// whose pixels are `wanted` (by the time the next call collects it) is copied: the others
    /// come back `Unread` (issue 2200: headless, Crysis spent 10-15% of its main thread reading
    /// back and copying frames nobody looked at; user32 frame_pixels_wanted).
    #[cfg(not(target_family = "wasm"))]
    pub fn read_frame_late(&mut self, out: &mut Vec<u8>, wanted: bool) -> Late {
        let shown = self.shown();
        if self.readback.sync {
            out.resize((self.width * self.height * 4) as usize, 0);
            self.read_rect_of(shown, 0, 0, self.width as i32, self.height as i32, out);
            return Late::Read(self.width, self.height);
        }
        let late = match self.readback.last.replace((self.width, self.height)) {
            Some((w, h)) => Late::Unread(w, h),
            None => Late::First,
        };
        if self.readback.pending.is_none() && !wanted {
            // Nothing to collect or start; the frame's commands still go to the GPU now.
            unsafe { self.gl.flush() };
            return late;
        }
        // The window shows frames at the program's size (its pixels are in guest memory, see
        // user32): drawn at a higher scale, they are downsampled first. (The browser's canvas
        // shows them whole.)
        if let Err(e) = self.bind_read(shown) {
            log::error!("OpenGL: {e}");
        }
        let gl = &self.gl;
        let rb = &mut self.readback;
        let mut got = late;
        unsafe {
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, Some(rb.pbo));
            if let Some((w, h)) = rb.pending.take() {
                out.resize((w * h * 4) as usize, 0);
                // GLES has no glGetBufferSubData.
                let p = gl.map_buffer_range(
                    glow::PIXEL_PACK_BUFFER,
                    0,
                    out.len() as i32,
                    glow::MAP_READ_BIT,
                );
                if !p.is_null() {
                    std::ptr::copy_nonoverlapping(p, out.as_mut_ptr(), out.len());
                }
                gl.unmap_buffer(glow::PIXEL_PACK_BUFFER);
                got = Late::Read(w, h);
            }
            if wanted {
                let size = (self.width * self.height * 4) as usize;
                if size != rb.size {
                    gl.buffer_data_size(glow::PIXEL_PACK_BUFFER, size as i32, glow::STREAM_READ);
                    rb.size = size;
                }
                let (w, h) = (self.width as i32, self.height as i32);
                gl.read_pixels(
                    0,
                    0,
                    w,
                    h,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelPackData::BufferOffset(0),
                );
                rb.pending = Some((self.width, self.height));
                #[cfg(test)]
                {
                    rb.copies += 1;
                }
            }
            gl.bind_buffer(glow::PIXEL_PACK_BUFFER, None);
            // Send the copy on its own, so collecting it waits for nothing drawn after it.
            gl.flush();
        }
        self.done_reading();
        got
    }

    /// Tests: the frame copies `read_frame_late` started.
    #[cfg(all(test, not(target_family = "wasm")))]
    pub fn readback_copies(&self) -> u32 {
        self.readback.copies
    }

    /// A rectangle of what is drawn so far, in the program's pixels, as RGBA rows, bottom row
    /// first.
    ///
    /// While the core profile has the context, its framebuffer 0: the back buffer, whatever
    /// the GL 1.x program's glReadBuffer.
    pub fn read_rect(&mut self, x: i32, y: i32, width: i32, height: i32, out: &mut [u8]) {
        let src = if self.lent {
            self.fbo
        } else {
            self.framebuffer(self.read)
        };
        self.read_rect_of(src, x, y, width, height, out);
    }

    /// `read_rect` of the framebuffer `src`.
    fn read_rect_of(
        &mut self,
        src: Framebuffer,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        out: &mut [u8],
    ) {
        if let Err(e) = self.bind_read(src) {
            log::error!("OpenGL: {e}");
        }
        unsafe {
            self.gl.read_pixels(
                x,
                y,
                width,
                height,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(out)),
            );
        }
        self.done_reading();
    }
}

#[cfg(all(test, not(target_family = "wasm")))]
mod tests_readback_late;

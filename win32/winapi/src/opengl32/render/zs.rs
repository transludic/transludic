//! glReadPixels of GL_DEPTH_COMPONENT and GL_STENCIL_INDEX (GL 1.1 spec 4.3.2) on a backend
//! that can't read either: GLES 3.0's and WebGL2's glReadPixels read colour only, and neither
//! samples stencil. So the depth/stencil buffer is copied (glBlitFramebuffer, GLES 3.0
//! 4.3.3) into a DEPTH24_STENCIL8 texture of the rectangle's size and turned into colour:
//!
//! - stencil: drawn through the stencil test, one pass per bit (GL_EQUAL with that bit as
//!   reference and mask), each adding the bit's value to alpha (GL_ONE, GL_ONE blending);
//! - depth: the texture sampled with texelFetch and its 24 bits written to red (high byte),
//!   green and blue,
//!
//! then read back as RGBA8, which is exact. The window's depth buffer is 24-bit
//! (`Renderer::new`), as Mesa's Z24_UNORM_S8_UINT: values come back as Mesa reads them
//! (main/readpix.c read_depth_pixels, read_stencil_pixels).

use super::*;

const ZS_VERTEX: &str = "#version 300 es
void main() {
    // A triangle covering the viewport: (-1, -1), (3, -1), (-1, 3).
    vec2 p = vec2(float((gl_VertexID & 1) << 2), float((gl_VertexID & 2) << 1)) - 1.0;
    gl_Position = vec4(p, 0.0, 1.0);
}
";

const ZS_FRAGMENT: &str = "#version 300 es
precision highp float;
precision highp int;
uniform highp sampler2D u_depth;
uniform int u_mode;
uniform float u_bit;
out vec4 o_color;
void main() {
    if (u_mode == 0) {
        float d = texelFetch(u_depth, ivec2(gl_FragCoord.xy), 0).r;
        // round, not + 0.5: above 2^23 a float can't hold the half (1.0 gave 2^24).
        uint n = uint(round(clamp(d, 0.0, 1.0) * 16777215.0));
        o_color = vec4(float(n >> 16u), float((n >> 8u) & 255u), float(n & 255u), 0.0) / 255.0;
    } else {
        o_color = vec4(0.0, 0.0, 0.0, u_bit);
    }
}
";

/// The program that turns depth and stencil into colour, made on first use.
pub(super) struct ZsProgram {
    program: Program,
    u_mode: Option<UniformLocation>,
    u_bit: Option<UniformLocation>,
}

impl Renderer {
    fn zs_program(
        &mut self,
    ) -> Result<(Program, Option<UniformLocation>, Option<UniformLocation>), String> {
        if let Some(p) = &self.zs_program {
            return Ok((p.program, p.u_mode.clone(), p.u_bit.clone()));
        }
        let gl = &self.gl;
        unsafe {
            let program = gl.create_program()?;
            for (kind, src) in [
                (glow::VERTEX_SHADER, ZS_VERTEX),
                (glow::FRAGMENT_SHADER, ZS_FRAGMENT),
            ] {
                let s = gl.create_shader(kind)?;
                gl.shader_source(s, src);
                gl.compile_shader(s);
                if !gl.get_shader_compile_status(s) {
                    return Err(gl.get_shader_info_log(s));
                }
                gl.attach_shader(program, s);
            }
            gl.link_program(program);
            if !gl.get_program_link_status(program) {
                return Err(gl.get_program_info_log(program));
            }
            let p = ZsProgram {
                program,
                u_mode: gl.get_uniform_location(program, "u_mode"),
                u_bit: gl.get_uniform_location(program, "u_bit"),
            };
            let out = (p.program, p.u_mode.clone(), p.u_bit.clone());
            self.zs_program = Some(p);
            Ok(out)
        }
    }

    /// The depth and stencil of a rectangle of the window, in the program's pixels (at a
    /// scale above 1, one sample of each pixel's k x k: depth and stencil can't be averaged),
    /// as RGBA rows, bottom row first: red, green and blue the 24-bit depth (red its high
    /// byte), alpha the stencil. GL state the front mirrors is changed: the caller sets it
    /// again (front.rs apply_gles). None if the GL objects can't be made.
    pub fn read_depth_stencil(
        &mut self,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> Option<Vec<u8>> {
        let n = usize::try_from(width)
            .ok()?
            .checked_mul(usize::try_from(height).ok()?)?
            .checked_mul(4)?;
        let mut out = vec![0u8; n];
        let (program, u_mode, u_bit) = match self.zs_program() {
            Ok(p) => p,
            Err(e) => {
                log::error!("OpenGL: depth/stencil readback program: {e}");
                return None;
            }
        };
        let k = self.scale as i32;
        let gl = &self.gl;
        let made = unsafe {
            (|| -> Result<_, String> {
                let tex = gl.create_texture()?;
                let rb = gl.create_renderbuffer()?;
                let with_zs = gl.create_framebuffer()?;
                let color_only = gl.create_framebuffer()?;
                Ok((tex, rb, with_zs, color_only))
            })()
        };
        let (tex, rb, with_zs, color_only) = match made {
            Ok(o) => o,
            Err(e) => {
                log::error!("OpenGL: depth/stencil readback: {e}");
                return None;
            }
        };
        const FRONT_AND_BACK: u32 = glow::FRONT_AND_BACK;
        unsafe {
            gl.active_texture(glow::TEXTURE0);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.tex_storage_2d(glow::TEXTURE_2D, 1, glow::DEPTH24_STENCIL8, width, height);
            for p in [glow::TEXTURE_MIN_FILTER, glow::TEXTURE_MAG_FILTER] {
                gl.tex_parameter_i32(glow::TEXTURE_2D, p, glow::NEAREST as i32);
            }
            size(gl, rb, glow::RGBA8, width as u32, height as u32);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(with_zs));
            gl.framebuffer_texture_2d(
                glow::FRAMEBUFFER,
                glow::DEPTH_STENCIL_ATTACHMENT,
                glow::TEXTURE_2D,
                Some(tex),
                0,
            );
            gl.framebuffer_renderbuffer(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(rb),
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(color_only));
            gl.framebuffer_renderbuffer(
                glow::FRAMEBUFFER,
                glow::COLOR_ATTACHMENT0,
                glow::RENDERBUFFER,
                Some(rb),
            );
            gl.draw_buffers(&[glow::COLOR_ATTACHMENT0]);
            gl.read_buffer(glow::COLOR_ATTACHMENT0);

            // Nothing but the passes below may change what lands: no scissor, depth test,
            // culling, offset or dithering.
            for cap in [
                glow::SCISSOR_TEST,
                glow::DEPTH_TEST,
                glow::CULL_FACE,
                glow::POLYGON_OFFSET_FILL,
                glow::DITHER,
                glow::BLEND,
                glow::STENCIL_TEST,
            ] {
                gl.disable(cap);
            }
            // The window's depth and stencil (the front buffer's are the same storage).
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(self.fbo));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(with_zs));
            let (x0, y0) = (x.saturating_mul(k), y.saturating_mul(k));
            let (x1, y1) = (
                x.saturating_add(width).saturating_mul(k),
                y.saturating_add(height).saturating_mul(k),
            );
            let mask = glow::DEPTH_BUFFER_BIT | glow::STENCIL_BUFFER_BIT;
            gl.blit_framebuffer(x0, y0, x1, y1, 0, 0, width, height, mask, glow::NEAREST);

            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(with_zs));
            gl.viewport(0, 0, width, height);
            gl.color_mask(true, true, true, true);
            gl.clear_color(0., 0., 0., 0.);
            gl.clear(glow::COLOR_BUFFER_BIT);
            // Not bound while it is attached to the framebuffer drawn: WebGL2 refuses that
            // draw as a feedback loop (GL_INVALID_OPERATION) whatever the shader samples.
            gl.bind_texture(glow::TEXTURE_2D, None);
            gl.use_program(Some(program));
            // Stencil: alpha is the sum of the bits set.
            gl.uniform_1_i32(u_mode.as_ref(), 1);
            gl.color_mask(false, false, false, true);
            gl.enable(glow::STENCIL_TEST);
            gl.stencil_mask_separate(FRONT_AND_BACK, 0);
            gl.stencil_op_separate(FRONT_AND_BACK, glow::KEEP, glow::KEEP, glow::KEEP);
            gl.enable(glow::BLEND);
            gl.blend_func(glow::ONE, glow::ONE);
            for bit in 0..8 {
                let b = 1u32 << bit;
                gl.stencil_func_separate(FRONT_AND_BACK, glow::EQUAL, b as i32, b);
                gl.uniform_1_f32(u_bit.as_ref(), b as f32 / 255.0);
                gl.draw_arrays(glow::TRIANGLES, 0, 3);
            }
            gl.disable(glow::BLEND);
            gl.disable(glow::STENCIL_TEST);
            // Depth: sampled from the copy, which is not attached to the framebuffer drawn.
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(color_only));
            gl.color_mask(true, true, true, false);
            gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            gl.uniform_1_i32(u_mode.as_ref(), 0);
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.pixel_store_i32(glow::PACK_ALIGNMENT, 1);
            gl.read_pixels(
                0,
                0,
                width,
                height,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelPackData::Slice(Some(&mut out)),
            );

            gl.delete_framebuffer(with_zs);
            gl.delete_framebuffer(color_only);
            gl.delete_renderbuffer(rb);
            gl.delete_texture(tex);
            // What the front's draws assume (`new`, `reclaim`); the next draw sets the rest.
            gl.use_program(Some(self.program));
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(self.fbo));
            gl.read_buffer(glow::COLOR_ATTACHMENT0);
        }
        self.using_clip = false;
        self.bind_buffers();
        self.last = None;
        self.textured = None;
        self.bound = None;
        Some(out)
    }
}
